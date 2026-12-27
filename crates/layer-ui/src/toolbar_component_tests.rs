fn check_choice_items(s: &mut UiSession<Recorder>, id: &str) {
    let choice = |state: &UiState| {
        state.tool_options().into_iter().find(|o|
            matches!(o, ToolOption::Choice { id: key, .. } if *key == id)).unwrap()
    };
    let original = choice(s.state());
    let ToolOption::Choice { items, .. } = &original else { panic!() };
    assert_eq!(items.iter().filter(|i| i.selected).count(), 1);
    for item in items {
        let wrapped = s.test_wrap_control(ControlSurface::Toolbar, item.action.clone()).unwrap();
        s.dispatch(wrapped).unwrap();
        let current = choice(s.state());
        assert!(original.same_schema(&current));
        let ToolOption::Choice { items: selected, .. } = current else { panic!() };
        assert_eq!(selected.iter().filter(|i| i.selected).count(), 1);
        assert!(selected.iter().any(|i| i.selected && i.action == item.action),
            "published {id} choices are accepted toolbar edits");
    }
}

#[test]
fn language_refresh_retains_toolbar_editor_schema_and_action_context() {
    let mut s = session(Platform::Gtk);
    for command in [CommandId::Pen, CommandId::Pencil, CommandId::Brush, CommandId::Blend, CommandId::Fill, CommandId::AutoSelect, CommandId::EncloseFill, CommandId::RectangleSelect, CommandId::Zoom] {
        s.dispatch(UiAction::Invoke { command }).unwrap();
        let context = s.state().toolbar_context();
        let initial = s.state().tool_options();
        for theme in [Theme::Light,Theme::Dark] {
        s.dispatch(UiAction::SetTheme {theme:Some(theme)}).unwrap();
        for language in UiLanguage::ALL {
            s.set_localization(Localizer::shared(language));
            if command == CommandId::Zoom {
                let help = s.state().localization.text(MessageId::ZOOM_TOOL_CENTER_ON_CLICK_TOOLTIP);
                assert!(!help.is_empty());
                for keymap in ["capy", "photoshop"] {
                    crate::keymaps::select(&mut s.state.settings, keymap).unwrap();
                    s.refresh_shortcuts(true);
                    let center = s.state().commands.iter().find(|entry|entry.id == CommandId::CenterZoomClicks).unwrap();
                    assert_eq!(center.label, s.state().localization.text(MessageId::COMMAND_CENTER_ZOOM_CLICKS));
                    assert!(center.tooltip.starts_with(help.as_ref()));
                    assert_ne!(center.label.as_ref(), help.as_ref());
                    if language == UiLanguage::English {
                        assert_eq!(center.label.as_ref(), "Center on click");
                        assert_eq!(help.as_ref(), "Move the clicked point to the center of the view when you click to zoom in or out.");
                    }
                }
            }
            let updated = s.state().tool_options();
            if s.layer_interaction.tool.region().is_some() {
                for id in ["selection-source","close-gaps","region-edges"] {
                    let ToolOption::Choice {segmented,labeled,label,items,..}=updated.iter().find(|option|matches!(option,ToolOption::Choice {id:current,..} if *current==id)).unwrap() else {unreachable!()};
                    assert!(*segmented && *labeled && !label.is_empty());
                    assert!(items.iter().all(|item|!item.label.is_empty() && crate::icon_ships(item.icon)));
                }
            }
            assert_eq!(initial.len(), updated.len());
            assert!(initial.iter().zip(&updated).all(|(before, after)| before.same_schema(after)));
            assert_eq!(context, s.state().toolbar_context());
            if let Some(ToolOption::Numeric(field)) = updated.iter().find(|option| matches!(option, ToolOption::Numeric(_))) {
                let mut different = field.clone();
                different.id = "different-control";
                assert!(!ToolOption::Numeric(field.clone()).same_schema(&ToolOption::Numeric(different)));
            }
        }
        }
    }
}

#[test]
fn toolbar_resets_use_tool_defaults_and_reject_stale_context() {
    let mut s = session(Platform::Gtk);
    let original = s.state().brush.diameter;
    let context = s.state().toolbar_context();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 517. }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.42 }).unwrap();
    let reset_size = s.test_wrap_control(ControlSurface::ToolPanel, UiAction::ResetToolSetting { id: "size".into() }).unwrap();
    let reset_opacity = s.test_wrap_control(ControlSurface::Toolbar, UiAction::ResetToolSetting { id: "opacity".into() }).unwrap();
    s.dispatch(reset_size).unwrap();
    assert_eq!(s.state().brush.diameter, original);
    assert_eq!(s.state().brush.opacity, 0.42);
    assert!(!s.tools.overrides.get(&context.brush).unwrap().contains_key("size"));
    s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    let fill_opacity = s.state().tool_settings.iter().find(|f| f.id == "opacity").unwrap().value;
    s.dispatch(reset_opacity).unwrap();
    assert_eq!(s.state().tool_settings.iter().find(|f| f.id == "opacity").unwrap().value, fill_opacity);
    let default = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
    s.dispatch(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.72 }).unwrap();
    s.dispatch(UiAction::ResetToolSetting { id: "tolerance".into() }).unwrap();
    assert_eq!(s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value, default);
    assert!(s.dispatch(UiAction::ResetToolSetting { id: "size".into() }).is_err());
    let opacity = ToolbarNumericBinding::BrushStrength.numeric();
    let value = opacity.resolve(0., NumericOperation::Position { position: 0.427 }).unwrap();
    assert!((value.value - 0.43).abs() < 1e-6);
    assert_eq!(value.text, "43 %");
}

#[test]
fn toolbar_components_edit_shared_parameters_and_reject_obsolete_contexts() {
    let mut s = session(Platform::Gtk);
    let context = s.state().toolbar_context();
    let history = s.capture_workspace().unwrap().history;
    let controls0 = s.test_controls();
    let size_ref0 = controls0.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
    let set_size = |r, value| ControlInput::activate(r, UiAction::SetToolSetting { id: "size".into(), value });
    for value in [0.5, 27.3, 2048.0] {
        s.dispatch(set_size(size_ref0, value)).unwrap();
        assert_eq!(s.state().brush.diameter, value);
        assert_eq!(
            s.state()
                .tool_settings
                .iter()
                .find(|f| f.id == "size")
                .unwrap()
                .value,
            value
        );
        assert_eq!(
            context,
            s.state().toolbar_context(),
            "value updates retain editors"
        );
    }
    let opacity_edit = s.test_wrap_control(ControlSurface::Toolbar, UiAction::SetToolSetting { id: "opacity".into(), value: 0.42 }).unwrap();
    s.dispatch(opacity_edit).unwrap();
    assert_eq!(s.state().brush.opacity, 0.42);
    assert_eq!(
        history,
        s.capture_workspace().unwrap().history,
        "numeric edits are not layout changes"
    );
    assert!(s.dispatch(set_size(size_ref0, f32::NAN)).is_err());
    invoke(&mut s, CommandId::Eraser);
    let eraser_size = s.state().brush.diameter;
    s.dispatch(set_size(size_ref0, 17.0)).unwrap();
    assert_eq!(s.state().brush.diameter, eraser_size);
    s.dispatch(UiAction::SelectBrush { id: context.brush })
        .unwrap();
    assert_ne!(
        context,
        s.state().toolbar_context(),
        "returning to the same brush does not revive a stale edit"
    );
    let returned_size = s.state().brush.diameter;
    s.dispatch(set_size(size_ref0, 17.0)).unwrap();
    assert_eq!(s.state().brush.diameter, returned_size);
    assert!(s.test_controls().wrap_action(ControlSurface::ToolPanel, UiAction::Invoke { command: CommandId::Undo }).is_none());
    let fresh_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
    let mut next = session(Platform::Gtk);
    next.inherit_window_state(&s).unwrap();
    let next_before = next.state().brush.diameter;
    next.dispatch(set_size(fresh_ref, 17.)).unwrap();
    assert_eq!(
        next.state().brush.diameter,
        next_before,
        "replacing a document invalidates otherwise identical targets"
    );
    use layer_core::DefaultBrushPreset as P;
    let binding = ToolbarNumericBinding::BrushStrength;
    for (preset, id) in [(P::Pencil,"flow"),(P::Paintbrush,"flow"),(P::Eraser,"flow"),
        (P::Smudge,"flow"),(P::CloneStamp,"flow"),(P::HealingBrush,"flow"),
        (P::SpotHealingBrush,"flow"),(P::LiquifyPush,"strength")] {
        s.dispatch(UiAction::SelectBrush { id:preset as u32 }).unwrap();
        let field=binding.field(s.state()).unwrap();
        assert_eq!((field.id,field.label.as_ref()),(id,"Strength"),"{preset:?}");
        let context=s.state().toolbar_context();
        let strength_ref = s.test_controls().resolve_toolbar_slider(binding).unwrap().edit;
        let opacity=s.engine.configured_brush().opacity;
        for value in [0.37,0.] {
            s.dispatch(ControlInput::activate(strength_ref, UiAction::SetToolSetting { id: id.into(), value })).unwrap();
            assert_eq!(binding.field(s.state()).unwrap().value,value,"{preset:?}");
            let brush=s.engine.configured_brush();
            assert_eq!(if id=="strength" {brush.deform.strength} else {brush.flow},value,"{preset:?}");
            assert_eq!(brush.opacity,opacity,"{preset:?}: Strength preserves Opacity");
            assert_eq!(context,s.state().toolbar_context());
        }
        for value in [f32::NAN,-0.01,1.01] {
            assert!(s.dispatch(ControlInput::activate(strength_ref, UiAction::SetToolSetting { id: id.into(), value })).is_err());
            assert_eq!(binding.field(s.state()).unwrap().value,0.);
        }
    }
    let stale_strength = s.test_controls().resolve_toolbar_slider(binding).unwrap().edit;
    invoke(&mut s,CommandId::Fill);
    assert!(binding.field(s.state()).is_none());
    assert!(s.test_controls().resolve_toolbar_slider(binding).is_none());
    s.dispatch(ControlInput::activate(stale_strength, UiAction::SetToolSetting { id: "strength".into(), value: 0.4 })).unwrap();
}

#[test]
fn toolbar_options_follow_tools_and_preserve_completion_actions() {
    let mut s = session(Platform::Gtk);
    let check_fields = |state: &crate::UiState, tool: CommandId| {
        let options = state.tool_options();
        assert_eq!(options.iter().filter_map(|o| if let ToolOption::Numeric(f) = o { Some(f.id) } else { None })
            .collect::<Vec<_>>(), state.tool_settings.iter().map(|f| f.id).collect::<Vec<_>>(), "{tool:?}: shared field order");
        for field in &state.tool_settings {
            assert_eq!(field.group_id.is_empty(), field.group.is_empty(), "{tool:?}/{}: heading identity", field.id);
            if matches!(field.id, "opacity" | "selection_feather") && !matches!(tool, CommandId::Brush | CommandId::Eraser) {
                assert!(field.group_id.is_empty(), "{tool:?}/{}: standalone setting", field.id);
            }
            assert!(
                options
                    .iter()
                    .any(|o| matches!(o, ToolOption::Numeric(f) if f == field))
            );
        }
    };
    for tool in [CommandId::Brush, CommandId::Eraser, CommandId::Fill,
        CommandId::RectangleSelect, CommandId::Gradient, CommandId::Eyedropper] {
        s.dispatch(UiAction::Invoke { command: tool }).unwrap();
        check_fields(s.state(), tool);
        let options = s.state().tool_options();
        for action in &s.state().tool_actions {
            assert!(options.iter().any(|o| match o {
                ToolOption::Action { state, .. } => state.id == action.command,
                ToolOption::Choice { items, .. } => items.iter().any(|i| i.action
                    == UiAction::Invoke {
                        command: action.command
                    }),
                _ => false,
            }));
        }
    }
    for tool in [CommandId::EncloseFill, CommandId::EllipseSelect, CommandId::PolygonSelect,
        CommandId::Figure, CommandId::LassoFill, CommandId::Crop] {
        invoke(&mut s, tool);
        check_fields(s.state(), tool);
        if tool == CommandId::Crop { invoke(&mut s, CommandId::CancelTransform); }
    }
    invoke(&mut s, CommandId::Brush);
    use layer_core::DefaultBrushPreset as P;
    for (preset, primary) in [
        (P::Pencil, vec!["size", "flow", "material_hardness"]),
        (P::GPen, vec!["size", "flow", "smoothing_strength"]),
        (P::HogFlat, vec!["size", "flow", "pull", "charge"]),
        (P::WetRound, vec!["size", "flow", "charge", "pull"]),
        (P::WatercolorWash, vec!["size", "watercolor_strength", "water_load"]),
        (P::FlatWash, vec!["size", "watercolor_strength", "water_load", "angle"]),
        (P::Smudge, vec!["size", "flow", "pull"]),
        (P::LiquifyPush, vec!["size", "strength"]),
    ] {
        s.dispatch(UiAction::SelectBrush {id:preset as u32}).unwrap();
        let fields=s.state().tool_settings.clone();
        assert_eq!(fields.iter().take(primary.len()).map(|f|f.id).collect::<Vec<_>>(),primary);
        assert!(fields[..primary.len()].iter().all(|f|f.group_id.is_empty()));
        let options=s.state().tool_options();
        assert_eq!(options.iter().filter_map(|o|if let ToolOption::Numeric(f)=o {Some(f.id)} else {None})
            .collect::<Vec<_>>(),fields.iter().map(|f|f.id).collect::<Vec<_>>());
        for id in primary.iter().copied().filter(|id|*id!="size") {
            let value=fields.iter().find(|f|f.id==id).unwrap().numeric.min as f32;
            s.dispatch(UiAction::SetToolSetting {id:id.into(),value}).unwrap();
        }
        if preset==P::WetRound {
            s.dispatch(UiAction::SetToolSetting {id:"dilution".into(),value:0.}).unwrap();
            let options=s.state().tool_options();
            let mixing=options.iter().position(|o|matches!(o,ToolOption::Choice {id:"color-mixing",..})).unwrap();
            let last_primary=options.iter().position(|o|matches!(o,ToolOption::Numeric(f) if f.id=="pull")).unwrap();
            let opacity=options.iter().position(|o|matches!(o,ToolOption::Numeric(f) if f.id=="opacity")).unwrap();
            assert!(last_primary<mixing && mixing<opacity);
        }
        assert!(fields.iter().zip(&s.state().tool_settings).all(|(a,b)|a.id==b.id && a.group_id==b.group_id));
    }
    s.dispatch(UiAction::SelectBrush {id:P::Paintbrush as u32}).unwrap();
    let selection = rectangle([100., 100., 300., 300.]);
    s.fill_selection(selection).unwrap();
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    assert!(s.state().toolbar_context().operation);
    assert!(
        matches!(s.state().tool_options()[0], ToolOption::Action { ref state, .. } if state.id == CommandId::ApplyTransform)
    );
    for (i, option) in s.state().tool_options().iter().enumerate() {
        if matches!(option, ToolOption::Action { state, .. } if matches!(state.id, CommandId::ApplyTransform | CommandId::CancelTransform))
        {
            assert!(i < 2);
        }
    }
}

#[test]
fn toolbar_options_keep_fitting_rows_before_tall_fields_overflow() {
    for (width, height, sizes) in [
        (1308., 36., [[36., 36.], [36., 36.], [100., 54.], [36., 36.]]),
        (100., 90., [[80., 36.], [36., 36.], [36., 54.], [36., 36.]]),
    ] {
        let layout = tool_options_layout(width, height, Axis::Horizontal, &sizes, [36., 36.], 10.);
        for field in &layout.fields[..2] {
            let bounds = field.expect("fitting prefix remains visible");
            assert_eq!(bounds.height, 36.);
            assert!(bounds.y + bounds.height <= height);
            assert!(bounds.intersection(layout.more).is_none());
        }
        assert!(layout.fields[2..].iter().all(Option::is_none));
    }
}

#[test]
fn toolbar_component_defaults_round_trip_on_supported_hosts() {
    for (preset, platform) in WorkspacePreset::ALL.into_iter().flat_map(|p| Platform::ALL.map(|platform| (p, platform))) {
        let layout = preset.layout(platform);
        layout.validate().unwrap();
        let loaded: DockLayout =
            serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
        assert_eq!(layout, loaded);
        if preset == WorkspacePreset::Painter {
            let panel = layout
                .panels
                .iter()
                .find(|p| {
                    p.tiles()
                        .iter()
                        .any(|t| t.control == ToolbarControl::BrushSizeSlider)
                })
                .unwrap()
                .id;
            assert!(matches!(panel, Panel::CustomToolbar(_)));
            assert_eq!(
                layout.group_edge(layout.panel_group(panel).unwrap()),
                Some(Edge::Left)
            );
            assert_eq!(
                layout
                    .panel(panel)
                    .unwrap()
                    .tiles()
                    .iter()
                    .map(|t| t.control)
                    .collect::<Vec<_>>(),
                [ToolbarControl::BrushSizeSlider,
                    ToolbarControl::ColorPicker, ToolbarControl::BrushStrengthSlider,
                    ToolbarControl::Command { command: CommandId::Undo }, ToolbarControl::Command { command: CommandId::Redo }]
            );
        }
        if preset == WorkspacePreset::Photographer {
            assert_eq!(
                layout
                    .panel(Panel::Commands)
                    .unwrap()
                    .tiles()
                    .last()
                    .unwrap()
                    .control,
                ToolbarControl::TOOL_OPTIONS
            );
        }
    }
    let mut header = HeaderLayout::default();
    assert!(
        header
            .add(
                HeaderZone::Left,
                None,
                &[HeaderItem::Tool {
                    control: ToolbarControl::TOOL_OPTIONS
                }]
            )
            .is_err()
    );
}

#[test]
fn toolbar_dry_settings_preserve_writing_size_and_default_pose_footprints() {
    use layer_core::DefaultBrushPreset as P;
    let mut s=session(Platform::Gtk);
    for (preset,diameter,poses,loading,softness,gain) in [
        (P::Pencil,14f64,[[0.65f64,0.65],[1.,0.65],[4.8,1.2]],0.65,0.14,0.7),
        (P::PointyPencil,10.,[[0.55,0.55],[0.9,0.5],[5.,0.8]],0.60,0.14,0.7),
        (P::ShadingPencil,37.,[[0.28,0.28],[1.,0.55],[2.6,0.8]],0.65,0.05,0.63),
        (P::Charcoal,24.,[[0.65,0.65],[1.,0.65],[2.,0.8]],0.55,0.05,0.85),
        (P::Chalk,46.,[[1.,0.8],[1.6,1.],[1.8,1.05]],0.05,0.10,0.75),
        (P::PastelBlock,90.,[[1.,0.62],[1.95,1.2],[2.6,1.2]],0.50,0.16,0.85),
        (P::Crayon,28.,[[0.8,0.8],[1.,0.85],[2.4,1.]],0.30,0.30,0.7),
    ] {
        s.dispatch(UiAction::SelectBrush {id:preset as u32}).unwrap();
        let fields=&s.state().tool_settings;
        let ids=fields.iter().map(|f|f.id).filter(|id| !crate::tool_settings::editor_only(id)).collect::<Vec<_>>();
        let (expected_ids, ungrouped, angle_group) = match preset {
            P::Pencil => (["size","flow","material_hardness","smoothing_strength","angle","grain_depth","opacity"], 4, MessageId::TOOL_SETTING_GROUP_TIP.key()),
            P::PointyPencil => (["size","flow","smoothing_strength","angle","material_hardness","grain_depth","opacity"], 3, MessageId::TOOL_SETTING_GROUP_TIP.key()),
            P::Chalk | P::Crayon => (["size","flow","grain_depth","smoothing_strength","angle","material_hardness","opacity"], 4, MessageId::TOOL_SETTING_GROUP_TIP.key()),
            P::PastelBlock => (["size","flow","grain_depth","angle","smoothing_strength","material_hardness","opacity"], 5, ""),
            _ => (["size","flow","grain_depth","material_hardness","smoothing_strength","angle","opacity"], 5, MessageId::TOOL_SETTING_GROUP_TIP.key()),
        };
        assert_eq!(ids,expected_ids,"{preset:?}");
        assert!(fields[..ungrouped].iter().all(|f|f.group_id.is_empty() && f.group.is_empty()),"{preset:?}");
        assert_eq!(fields.iter().find(|f|f.id=="smoothing_strength").unwrap().label.as_ref(),"Smoothing");
        assert_eq!(fields.iter().find(|f|f.id=="angle").unwrap().group_id,angle_group,"{preset:?}");
        assert_eq!(fields.iter().find(|f|f.id=="opacity").unwrap().group_id,MessageId::TOOL_SETTING_GROUP_BLENDING.key());
        assert_eq!(fields.iter().find(|f|f.id=="angle").unwrap().label.as_ref(),"Tip angle");
        assert_eq!(fields.iter().find(|f|f.id=="grain_depth").unwrap().numeric.max,2.);
        let material=fields.iter().find(|f|f.id=="material_hardness").unwrap();
        assert_eq!(material.label.as_ref(),"Material hardness");
        assert_eq!((material.numeric.min,material.numeric.max,material.numeric.scale),(0.,1.,100.));
        assert!(material.numeric.endpoint_labels.is_none());
        let brush=s.engine.configured_brush();let dry=brush.contact.unwrap().dry.unwrap();
        assert_eq!((brush.flow,dry.loading,brush.contact.unwrap().pressure_gain),(gain,loading,1.),"{preset:?}: authored defaults");
        assert_eq!(material.value,loading);
        assert_eq!(dry.softness,softness);
        assert_eq!(dry.poses[1].radii[0].max(dry.poses[1].radii[1]),1.,"{preset:?}: 40° long axis");
        let writing=poses[1][0].max(poses[1][1]);
        for (pose,expected) in dry.poses.iter().zip(poses) {for (axis,&expected_radius) in expected.iter().enumerate() {
            assert!((f64::from(brush.diameter*pose.radii[axis])-diameter*expected_radius/writing).abs()<2e-5,
                "{preset:?}: full-pressure footprint axis{axis}");
        }}
        let mut support_brush=brush.clone();support_brush.diameter=24.;
        assert_eq!(support_brush.angle_radians,0.);
        assert_eq!(support_brush.shape,layer_core::BrushShape::default());
        assert_eq!(support_brush.path,layer_core::BrushPath::default());
        for tilt in [0f32,40.,60.] {for pressures in [[0.;4],[0.15;4],[0.45;4],[1.;4],[0.,0.15,0.45,1.]] {
            let points:Vec<_>=(0..5).map(|i|layer_core::StrokePoint {
                position:layer_core::Point{x:24.+i.min(3) as f32*80./3.,y:64.},pressure:pressures[i.min(3)],
                tilt:[tilt.to_radians(),0.],twist:0.,elapsed_micros:i as u32*4000,
            }).collect();
            let stroke=layer_core::Stroke::new(layer_core::StrokeId(1),s.engine.document().working.target.unwrap(),
                layer_core::StrokeTool::Brush,support_brush.clone(),points).unwrap();
            let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,s.engine.document().composition().color.space,&mut dabs);
            assert!(!dabs.is_empty());
            for dab in dabs {
                assert_eq!(dab.rotation,[1.,0.]);assert_eq!(&dab.previous[2..],&[1.,0.]);assert_eq!(dab.motion[1],0.);
                for previous in [false,true] {
                    let mut endpoint=dab;
                    if previous {endpoint.center.x-=dab.motion[0];endpoint.center.y-=dab.motion[1];endpoint.radii=[dab.previous[0],dab.previous[1]];}
                    endpoint.previous=[0.;4];
                    let bounds=endpoint.bounds();
                    assert!(bounds.min.y>=40. && bounds.max.y<=88.,"{preset:?} tilt={tilt} pressures={pressures:?}: {bounds:?}");
                }
            }
        }}
        for (id,value) in [("material_hardness",0.65),("grain_depth",2.)] {
            s.dispatch(UiAction::SetToolSetting {id:id.into(),value}).unwrap();
        }
        let brush=s.engine.configured_brush();let edited=brush.contact.unwrap().dry.unwrap();
        assert_eq!((edited.softness,edited.loading),(softness,0.65));
        assert_eq!(edited.poses,dry.poses);assert_eq!(brush.grain.as_ref().unwrap().depth,2.);
        let before=brush.clone();
        for (id,value) in [("grain_depth",2.01),("contact_softness",0.12),
            ("material_hardness",1.01),("spacing",0.2),("size_jitter",0.2),("rotation_jitter",0.2),("hardness",0.2)] {
            assert!(s.dispatch(UiAction::SetToolSetting {id:id.into(),value}).is_err(),"{preset:?}/{id}");
            assert_eq!(s.engine.configured_brush(),&before);
        }
    }
    s.dispatch(UiAction::SelectBrush {id:P::GPen as u32}).unwrap();
    for id in ["size_jitter","rotation_jitter","hardness"] {
        assert!(s.state().tool_settings.iter().any(|f|f.id==id),"legacy contact {id}");
    }
    assert!(!s.state().tool_settings.iter().any(|f|f.id=="spacing"),"swept contact hides spacing");
}

#[test]
fn toolbar_components_have_atomic_bounds_and_fill_remaining_width() {
    let tiles: Vec<_> = [
        ToolbarControl::Color,
        ToolbarControl::BrushSizeSlider,
        ToolbarControl::Divider,
        ToolbarControl::BrushStrengthSlider,
        ToolbarControl::TOOL_OPTIONS,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, control)| ToolbarTile::new(i as u32 + 1, control))
    .collect();
    for style in [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ] {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for (width, height) in [(32., 32.), (180., 300.), (900., 600.), (1600., 80.)] {
                let layout = toolbar_tile_layout(width, height, axis, &tiles, true, style);
                assert_eq!(layout.tiles.len(), tiles.len());
                assert_eq!(layout.insertion.len(), tiles.len() + 1);
                for (tile, b) in tiles.iter().zip(&layout.tiles) {
                    assert!((b.width > 0. || tile.control == ToolbarControl::Divider) && b.height >= 0. && b.x.is_finite() && b.y.is_finite());
                    if axis == Axis::Vertical { assert!(b.y + b.height <= height); }
                    for other in &layout.tiles {
                        if b != other {
                            assert!(b.intersection(*other).is_none());
                        }
                    }
                }
            }
        }
    }
    let layout = toolbar_tile_layout(1200., 36., Axis::Horizontal, &tiles, true, TileStyle::Small);
    let last = layout.tiles.last().unwrap();
    assert!(last.width > 500.);
    assert!((last.x + last.width + 2. - layout.grip.unwrap().x).abs() < 0.1);
    let ToolOptionsLayout { fields, more } = tool_options_layout(
        330.,
        36.,
        Axis::Horizontal,
        &[[100., 30.]; 3],
        [32., 32.],
        6.,
    );
    assert!(fields[0].is_some() && fields[1].is_some() && fields[2].is_none());
    assert!(more.x + more.width <= 330.);
    let ToolOptionsLayout { fields, more } =
        tool_options_layout(36., 36., Axis::Vertical, &[[100., 30.]], [32., 32.], 6.);
    assert!(fields[0].is_none() && more.height > 0.);
    let duplicates = vec![
        ToolbarTile::new(1, ToolbarControl::TOOL_OPTIONS),
        ToolbarTile::new(2, ToolbarControl::TOOL_OPTIONS),
    ];
    let layout = toolbar_tile_layout(
        900.,
        36.,
        Axis::Horizontal,
        &duplicates,
        true,
        TileStyle::Small,
    );
    assert_eq!(layout.tiles[0].width, layout.tiles[1].width);
    for axis in [Axis::Horizontal, Axis::Vertical] {
        for size in [0., 1., 20., 36., 80., 200., f32::NAN, f32::INFINITY] {
            let parts = toolbar_slider_layout(size, size, axis);
            for b in parts {
                assert!(
                    b.width.is_finite() && b.height.is_finite() && b.width >= 0. && b.height >= 0.
                );
            }
            let track = if axis == Axis::Horizontal {
                parts[1].width
            } else {
                parts[1].height
            };
            assert!(track >= 0.);
            if size.is_finite() {
                let leading = if axis == Axis::Horizontal { parts[1].x } else { parts[1].y };
                assert_eq!(leading, size - leading - track, "equal slider end insets");
            }
        }
    }
}

#[test]
fn toolbar_components_customize_and_restore_as_atomic_items() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Photographer.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    let before = s.state().workspace.layout.clone();
    let controls = [
        ToolbarControl::BrushSizeSlider,
        ToolbarControl::BrushStrengthSlider,
        ToolbarControl::TOOL_OPTIONS,
    ];
    customize(&mut s, CustomizationAction::InsertTools { panel: Panel::Commands, before: None });
    let picker_id = s.tool_picker().unwrap().id;
    for control in controls {
        assert!(
            s.tool_picker()
                .unwrap()
                .choices
                .iter()
                .any(|c| c.control == control)
        );
        customize(&mut s, CustomizationAction::PickerSelect { id: picker_id, control, selected: true });
    }
    customize(&mut s, CustomizationAction::ConfirmTools { id: picker_id });
    let added = s.state().workspace.layout.clone();
    let options = added
        .panel(Panel::Commands)
        .unwrap()
        .tiles()
        .iter()
        .find(|t| t.control == ToolbarControl::TOOL_OPTIONS)
        .unwrap()
        .id;
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(s.state().workspace.layout, before);
    invoke(&mut s, CommandId::RedoWorkspace);
    assert_eq!(s.state().workspace.layout, added);
    customize(&mut s, CustomizationAction::RemoveTool { panel: Panel::Commands, tile: options });
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(s.state().workspace.layout, added);
}

#[test]
fn toolbar_choices_keep_independent_selections_and_disable_unavailable_sliders() {
    for (language, source, sample_size) in [(UiLanguage::English, "Source", "Sample size"), (UiLanguage::Japanese, "参照対象", "取得範囲")] {
    let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk,
        Localizer::shared(language)).unwrap();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
        layout: WorkspacePreset::Photographer.layout(Platform::Gtk), ..WorkspaceState::default()
    }) }).unwrap();
    invoke(&mut s, CommandId::Pen);
    let presets: Vec<_> = s.state().tool_set.subtools.iter()
        .filter(|item| matches!(item.action, UiAction::SelectBrush { .. }))
        .take(2).map(|item| item.action.clone()).collect();
    assert_eq!(presets.len(), 2);
    let groups: Vec<_> = s.state().tool_set.groups.iter().filter(|item| item.selected)
        .map(|item| (item.label.clone(), item.icon)).collect();
    assert_eq!(groups.len(), usize::from(!s.state().tool_set.groups.is_empty()));
    for preset in presets {
        let wrapped = s.test_wrap_control(ControlSurface::Toolbar, preset.clone()).unwrap();
        s.dispatch(wrapped).unwrap();
        let state = s.state();
        assert_eq!(state.tool_set.groups.iter().filter(|item| item.selected)
            .map(|item| (item.label.clone(), item.icon)).collect::<Vec<_>>(), groups);
        assert!(state.tool_set.subtools.iter().any(|item| item.selected && item.action == preset));
        let ToolOption::Choice { items, .. } = state.tool_options().into_iter()
            .find(|option| matches!(option, ToolOption::Choice { id: "variant", .. })).unwrap()
            else { panic!() };
        assert_eq!(items.iter().filter(|item| item.selected).count(), 1);
        assert!(items.iter().any(|item| item.selected && item.action == preset));
    }
    invoke(&mut s, CommandId::Eyedropper);
    let choices = s.state().tool_options();
    assert!(choices.iter().any(|o| matches!(o, ToolOption::Choice { id: "variant", label, .. } if label.as_ref() == source)));
    assert!(choices.iter().any(|o| matches!(o, ToolOption::Choice { id: "sample-size", label, .. } if label.as_ref() == sample_size)));
    s.dispatch(UiAction::SetColorSampleSize { width: 101 })
        .unwrap();
    for id in ["variant", "sample-size"] {
        check_choice_items(&mut s, id);
    }
    assert!(ToolbarNumericBinding::BrushSize.field(s.state()).is_none());
    assert!(s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_none());
    key(&mut s, "Escape", true, false, false);
    invoke(&mut s, CommandId::AutoSelect);
    let options = s.state().tool_options();
    assert!(options.iter().any(|o| matches!(
        o,
        ToolOption::Choice {
            id: "selection-source",
            ..
        }
    )));
    invoke(&mut s, CommandId::Brush);
    let size = ToolbarNumericBinding::BrushSize.field(s.state()).unwrap();
    assert_eq!(size.id, "size");
    assert_eq!(size.numeric, NumericControl::brush_size());
    }
}

#[test]
fn toolbar_drawer_measurement_contains_all_components_across_styles_and_widths() {
    let controls = [
        ToolbarControl::Color,
        ToolbarControl::BrushSizeSlider,
        ToolbarControl::BrushStrengthSlider,
        ToolbarControl::Divider,
        ToolbarControl::TOOL_OPTIONS,
    ];
    for style in [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ] {
        for count in 1..=5 {
            for shift in 0..controls.len() {
                let tiles: Vec<_> = (0..count)
                    .map(|i| ToolbarTile::new(i as u32 + 1, controls[(i + shift) % controls.len()]))
                    .collect();
                for extra in (0..600).step_by(11) {
                    let width = style.size()[0] + 8. + extra as f32;
                    let height = toolbar_content_height(width, &tiles, style);
                    let layout =
                        toolbar_tile_layout(width, height, Axis::Vertical, &tiles, false, style);
                    for (i, b) in layout.tiles.iter().enumerate() {
                        assert!(
                            b.x >= 0.
                                && b.y >= 0.
                                && b.x + b.width <= width + 0.01
                                && b.y + b.height <= height + 0.01,
                            "{style:?} {width}×{height}: {b:?}"
                        );
                        for next in &layout.tiles[i + 1..] {
                            assert!(b.intersection(*next).is_none());
                        }
                        if tiles[i].control.slider().is_some() {
                            assert!(b.height >= 4. * (style.size()[1] + 2.) - 2.);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn options_preferences_round_trip_and_undo_without_losing_controls() {
    let mut s = session(Platform::Gtk);
    let layout = WorkspacePreset::Photographer.layout(Platform::Gtk);
    let tile = layout
        .panel(Panel::Commands)
        .unwrap()
        .tiles()
        .iter()
        .find(|t| t.control.options_style().is_some())
        .unwrap()
        .id;
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout,
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    let before = s.state().workspace.layout.clone();
    let style = ToolOptionsStyle {
        text: false,
        sliders: false,
    };
    customize(&mut s, CustomizationAction::SetToolOptionsStyle {
        panel: Panel::Commands,
        tile,
        style,
    });
    let after = s.state().workspace.layout.clone();
    assert_eq!(
        after
            .panel(Panel::Commands)
            .unwrap()
            .tiles()
            .iter()
            .find(|t| t.id == tile)
            .unwrap()
            .control
            .options_style(),
        Some(style)
    );
    let loaded: DockLayout = serde_json::from_str(&serde_json::to_string(&after).unwrap()).unwrap();
    assert_eq!(durable_layout(&after), durable_layout(&loaded));
    assert_eq!(
        serde_json::from_str::<ToolbarControl>(r#"{"kind":"tool_options"}"#).unwrap(),
        ToolbarControl::TOOL_OPTIONS
    );
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(s.state().workspace.layout, before);
    invoke(&mut s, CommandId::RedoWorkspace);
    assert_eq!(s.state().workspace.layout, after);
    s.dispatch(UiAction::ActivateTile {
        panel: Panel::Commands,
        tile,
    })
    .unwrap();
    let drawer = s.state().customization.drawer.as_ref().unwrap();
    assert_eq!(
        drawer.columns,
        vec![vec![Panel::Brushes], vec![Panel::ToolSettings]]
    );
    let p = drawer
        .placement(&after, [1600., 1000.], &[300., 200.])
        .unwrap();
    assert!(p.connection().is_some());
    assert_eq!(
        p.anchor.width,
        after.panel(Panel::Commands).unwrap().tile_style.size()[0]
    );
    assert!((p.bounds.x + p.bounds.width - p.anchor.x - p.anchor.width).abs() < 0.01);
    assert!(p.bounds.y > p.anchor.y + p.anchor.height);
}

#[test]
fn slider_styles_are_independent_saved_and_undoable() {
    for platform in Platform::ALL {
    let mut s = session(platform);
    let mut layout = WorkspacePreset::Painter.layout(platform);
    let panel = layout.add_toolbar(None, "Sliders", &[
        ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider, ToolbarControl::Color,
    ]).unwrap();
    let ids: Vec<_> = layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
        layout, ..WorkspaceState::default()
    }) }).unwrap();
    let before = s.state().workspace.layout.clone();
    let artwork = s.engine().document().revision;
    for (index, tile) in ids[..2].iter().copied().enumerate() {
        let target = ContextTarget::Tile { panel, tile };
        let menu = s.context_menu(target).unwrap();
        assert_eq!(menu.sections[0].iter().map(|item| (item.label.as_str(), item.selected)).collect::<Vec<_>>(),
            [("Show value", Some(false)), ("Expand to fit", Some(false))]);
        for option in 0..2 {
            let action = s.context_menu(target).unwrap().sections[0][option].action.clone().unwrap();
            s.dispatch(action).unwrap();
        }
        let view = s.panel_view(panel).unwrap();
        assert_eq!(view.tiles[index].slider_style, ToolbarSliderStyle { show_value: true, expand: true });
        assert_eq!(view.tiles[2].slider_style, ToolbarSliderStyle::default());
    }
    let after = s.state().workspace.layout.clone();
    let saved = serde_json::to_vec(&s.state().workspace).unwrap();
    assert_eq!(durable_workspace(&serde_json::from_slice::<WorkspaceState>(&saved).unwrap()), durable_workspace(&s.state().workspace));
    assert_eq!(s.engine().document().revision, artwork);
    for _ in 0..4 { invoke(&mut s, CommandId::UndoWorkspace); }
    assert_eq!(s.state().workspace.layout, before);
    for _ in 0..4 { invoke(&mut s, CommandId::RedoWorkspace); }
    assert_eq!(s.state().workspace.layout, after);
    let mut copy = after.clone();
    let duplicate = copy.duplicate_toolbar(panel, "Copied Sliders").unwrap();
    for (source, tile) in after.panel(panel).unwrap().tiles().iter().zip(copy.panel(duplicate).unwrap().tiles()) {
        assert_eq!(source.slider_style, tile.slider_style);
        assert_ne!(source.id, tile.id);
    }
    assert!(s.dispatch(UiAction::Customize { action: CustomizationAction::SetSliderStyle {
        panel, tile: ids[2], style: ToolbarSliderStyle { show_value: true, expand: true },
    } }).is_err());
    assert_eq!(s.state().workspace.layout, after);
}
}

#[test]
fn slider_expansion_fills_rows_without_stretching_neighbors() {
    for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled] {
        let [w, h] = style.size();
        let gap = style.gap();
        let mut tiles = vec![
            ToolbarTile { id: 1, control: ToolbarControl::BrushSizeSlider,
                slider_style: ToolbarSliderStyle { show_value: true, expand: true }, library_added: false },
            ToolbarTile { id: 2, control: ToolbarControl::BrushStrengthSlider,
                slider_style: ToolbarSliderStyle { show_value: true, expand: true }, library_added: false },
            ToolbarTile::new(3, ToolbarControl::Color),
        ];
        let width = w * 2. + gap;
        let height = 800.;
        let layout = toolbar_tile_layout(width, height, Axis::Vertical, &tiles, true, style);
        let a = layout.tiles[0];
        let b = layout.tiles[1];
        assert_eq!(a.y, b.y);
        assert_eq!(a.height, b.height);
        assert!(a.height > 600.);
        assert!(a.x + a.width <= b.x);
        assert_eq!(layout.tiles[2].height, h);
        assert_eq!(layout.tiles[2].y + h, height - 20. - gap);
        tiles[1].slider_style.expand = false;
        let mixed = toolbar_tile_layout(width, height, Axis::Vertical, &tiles, true, style);
        assert!(mixed.tiles[0].height > mixed.tiles[1].height);
        let compact = toolbar_tile_layout(width, 100., Axis::Vertical, &tiles, true, style);
        assert!(compact.tiles.iter().all(|b| b.y + b.height <= 100.));
        let stacked = toolbar_tile_layout(w, height, Axis::Vertical, &tiles[..2], true, style);
        assert!(stacked.tiles[0].y + stacked.tiles[0].height <= stacked.tiles[1].y);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let parts = toolbar_slider_styled_layout(a.width, a.height, axis, style, tiles[0].slider_style, true);
            assert!([parts.cap, parts.track].iter().all(|b| b.width >= 0. && b.height >= 0.));
            assert!(parts.cap.intersection(parts.track).is_none());
        }
    }
}

#[test]
fn slider_readouts_have_numeric_values_units_and_localized_labels() {
    let s = session(Platform::Gtk);
    for control in [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider] {
        let view = s.state().toolbar_component(control).unwrap();
        assert!(!view.value_label.is_empty());
        let field = view.numeric.unwrap();
        assert_eq!(field.numeric.unit, if control == ToolbarControl::BrushSizeSlider { "px" } else { "%" });
        for value in [field.numeric.min, field.value as f64, field.numeric.max] {
            let text = field.numeric.compact_value(value);
            assert!(!text.contains("px") && !text.contains('%'));
        }
    }
    for axis in [Axis::Horizontal, Axis::Vertical] {
        for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled] {
            for (value, long) in [("0.5", false), ("24", false), ("99", false), ("100", true), ("430", true), ("999", true), ("1000", true), ("2048", true)] {
                let metrics = toolbar_slider_readout_metrics(style, axis, value);
                assert_eq!(metrics.units_below, axis == Axis::Vertical
                    && (style == TileStyle::Small || (style == TileStyle::Medium && long)), "{axis:?}/{style:?}/{value}");
                assert_eq!(metrics.inset, PANEL_CONTROL_METRICS.field_padding);
                assert!(metrics.extent >= PANEL_CONTROL_METRICS.control_height * 2.);
            }
        }
    }
}

#[test]
fn vertical_options_shrink_before_reflowing_and_keep_more_accessible() {
    let tiles = vec![
        ToolbarTile::new(1, ToolbarControl::Color),
        ToolbarTile::new(2, ToolbarControl::TOOL_OPTIONS),
    ];
    for style in [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ] {
        let [w, h] = style.size();
        let grip = 20. + style.gap();
        let height = 3. * (h + style.gap()) + grip;
        let layout = toolbar_tile_layout(w, height, Axis::Vertical, &tiles, true, style);
        assert_eq!(layout.tiles[0].x, layout.tiles[1].x);
        assert!(layout.tiles[1].height < 8. * h);
        assert!(layout.tiles[1].y + layout.tiles[1].height <= height - grip);
        let fitting = tool_options_layout(
            w,
            layout.tiles[1].height,
            Axis::Vertical,
            &[[w, h]; 20],
            [w, h],
            4.,
        );
        assert!(fitting.more.height >= h);
    }
}

#[test]
fn compact_edge_moves_preserve_toolbar_identity_and_one_step_history() {
    let mut s = session(Platform::Gtk);
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let panel = layout
        .panels
        .iter()
        .find(|p| {
            p.tiles()
                .iter()
                .any(|t| t.control == ToolbarControl::BrushSizeSlider)
        })
        .unwrap()
        .id;
    let tiles = layout.panel(panel).unwrap().tiles().to_vec();
    assert!(
        layout
            .bands
            .iter()
            .any(|b| b.edge == Edge::Left && b.alignment == Some(EdgeAlignment::Center))
    );
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: layout.clone(),
            ..Default::default()
        }),
    })
    .unwrap();
    s.dispatch(UiAction::MovePanel {
        panel,
        target: DockTarget::CompactEdge {
            edge: Edge::Right,
            alignment: EdgeAlignment::Center,
        },
        viewport: [1200., 900.],
    })
    .unwrap();
    let moved = s.state().workspace.layout.clone();
    assert_eq!(moved.panel(panel).unwrap().tiles(), tiles);
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(durable_layout(&s.state().workspace.layout), durable_layout(&layout));
    invoke(&mut s, CommandId::RedoWorkspace);
    assert_eq!(durable_layout(&s.state().workspace.layout), durable_layout(&moved));
}

#[test]
fn toolbar_toolboxes_pack_rows_and_span_dividers_and_options() {
    let controls = [
        ToolbarControl::Color,
        ToolbarControl::Color,
        ToolbarControl::Color,
        ToolbarControl::Divider,
        ToolbarControl::Color,
        ToolbarControl::Color,
        ToolbarControl::TOOL_OPTIONS,
    ];
    let tiles: Vec<_> = controls
        .into_iter()
        .enumerate()
        .map(|(i, control)| ToolbarTile::new(i as u32, control))
        .collect();
    for style in [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ] {
        let [w, h] = style.size();
        for columns in [2, 3, 4] {
            let width = columns as f32 * (w + style.gap()) - style.gap();
            let layout = toolbar_tile_layout(width, 1000., Axis::Vertical, &tiles, true, style);
            let b = &layout.tiles;
            assert_eq!(b[0].y, b[1].y);
            assert!(b[1].x > b[0].x);
            if columns == 2 {
                assert!(b[2].y > b[1].y);
            }
            assert_eq!(b[3].width, width);
            assert_eq!(b[3].height, 8.);
            assert_eq!(b[6].x, 0.);
            assert_eq!(b[6].width, width);
            assert!(b[6].y >= b[5].y + h);
            let options = tool_options_layout(
                width,
                b[6].height,
                Axis::Vertical,
                &[[w, h]; 12],
                [w, h],
                2.,
            );
            let first = options.fields[0].unwrap();
            let second = options.fields[1].unwrap();
            assert_eq!(first.y, second.y);
            assert!(second.x > first.x);
            for cell in options.fields.into_iter().flatten() {
                assert!(cell.x + cell.width <= width && cell.y + cell.height <= b[6].height);
                assert!(cell.intersection(options.more).is_none());
            }
        }
    }
    // The new Photo band owns both top corners, so side panels start below it.
    let layout = WorkspacePreset::Photographer.layout(Platform::Gtk);
    let resolved = layout.workspace(1600., 1000., HEADER_HEIGHT, STATUS_HEIGHT);
    let top = resolved
        .groups
        .iter()
        .find(|g| g.active == Panel::Commands)
        .unwrap();
    assert_eq!(top.bounds.x, WORKSPACE_SPACING);
    assert_eq!(top.bounds.width, 1600. - 2. * WORKSPACE_SPACING);
    let tools = resolved
        .groups
        .iter()
        .find(|g| g.active == Panel::Toolbar)
        .unwrap();
    assert!(tools.bounds.y >= top.bounds.y + top.bounds.height);
}

#[test]
fn toolbar_number_width_samples_cover_ranges_and_units() {
    for spec in [
        NumericControl::brush_size(),
        NumericControl::percent(),
        NumericControl::number(-131072., 131072., 1., 0).unit("px"),
        NumericControl::number(0., 32., 1., 1).unit("px"),
        NumericControl::number(-180., 180., 1., 0).unit("°"),
    ] {
        for compact in [false, true] {
            let reserved = spec
                .width_samples(compact)
                .iter()
                .map(|s| s.chars().count())
                .max()
                .unwrap();
            for i in 0..=1000 {
                let v = spec.min + (spec.max - spec.min) * i as f64 / 1000.;
                let text = if compact {
                    spec.compact_text(v)
                } else {
                    spec.resolve(v, NumericOperation::Format).unwrap().text
                };
                assert!(
                    text.chars().count() <= reserved,
                    "{text} exceeds range reservation {reserved}"
                );
            }
        }
    }
}

#[test]
fn toolbar_field_icons_cover_published_settings_and_exist_in_the_bank() {
    let localizer = Localizer::shared(UiLanguage::English);
    let mut fields = Vec::new();
    for brush in brush_catalog() {
        fields.extend(tool_settings::controls(brush.id, &layer_core::default_brush(
            tools::preset(brush.id).unwrap(),
        ), &localizer));
    }
    fields.extend(region_tools::RegionTools::default().controls(&localizer));
    for constraint in [
        SelectionConstraint::Free,
        SelectionConstraint::Ratio,
        SelectionConstraint::Size,
    ] {
        let options = SelectionOptions {
            constraint,
            ..Default::default()
        };
        fields.extend(options.controls(&localizer));
        fields.extend(options.edge_controls(&localizer, true));
    }
    for id in fields.iter().map(|f| f.id).chain([
        "transform_x",
        "transform_y",
        "transform_width",
        "transform_height",
        "transform_angle",
    ]) {
        let icon = tool_setting_icon(id);
        assert_ne!(icon, "settings", "{id} needs a meaningful icon");
        assert!(crate::icon_ships(icon));
    }
}

#[test]
fn toolbar_choices_preserve_region_radio_bars() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::AutoSelect);
    let options = s.state().tool_options();
    let mode = options
        .iter()
        .find(|o| {
            matches!(
                o,
                ToolOption::Choice {
                    id: "selection-mode",
                    ..
                }
            )
        })
        .unwrap();
    let ToolOption::Choice {
        segmented, items, ..
    } = mode
    else {
        panic!()
    };
    assert!(*segmented);
    assert_eq!(items.len(), 4);
    check_choice_items(&mut s, "selection-mode");
    assert!(options.iter().any(|o| matches!(
        o,
        ToolOption::Choice {
            id: "selection-source",
            segmented: true,
            ..
        }
    )));
    assert!(
        options
            .iter()
            .filter(|o| matches!(
                o,
                ToolOption::Choice {
                    segmented: true,
                    ..
                }
            ))
            .count()
            == 4
    );

    let sizes = [[36., 36.], [36., 144.], [36., 36.]];
    let full = tool_options_layout(36., 288., Axis::Vertical, &sizes, [36., 36.], 2.);
    assert_eq!(full.fields[0].unwrap().height, 36.);
    assert_eq!(full.fields[1].unwrap().y, 38.);
    assert_eq!(full.fields[1].unwrap().height, 144.);
    assert_eq!(full.fields[2].unwrap().y, 184.);
    let short = tool_options_layout(36., 180., Axis::Vertical, &sizes, [36., 36.], 2.);
    assert!(short.fields[0].is_some());
    assert!(
        short.fields[1..].iter().all(Option::is_none),
        "overflow hides the entire bar"
    );

    let photo = WorkspacePreset::Photographer.layout(Platform::Gtk);
    let commands = photo.panel(Panel::Commands).unwrap().tiles();
    assert!(!commands.iter().any(|t| t.control
        == ToolbarControl::Command {
            command: CommandId::FlipHorizontal
        }));
    assert!(
        !commands
            .windows(2)
            .any(|p| p.iter().all(|t| t.control == ToolbarControl::Divider))
    );
}

#[test]
fn transform_position_reference_projects_beside_x_and_floating_modes_are_joined() {
    let mut s = transformed_photo("position anchor metadata");
    s.frame(1, 1).unwrap();
    let options = s.state().tool_options();
    let reference = options.iter().find(|option| matches!(option, ToolOption::Choice { id: "transform-reference", .. })).unwrap();
    let ToolOption::Choice { columns, beside, segmented, items, .. } = reference else { panic!("reference choice required") };
    assert_eq!(*columns, Some(3));
    assert_eq!(*beside, Some("transform_x"));
    assert!(*segmented);
    assert_eq!(items.len(), 9);
    assert_eq!(items.iter().filter(|item| item.selected).count(), 1);
    let encoded = serde_json::to_value(reference).unwrap();
    assert_eq!(encoded["Choice"]["beside"], "transform_x");
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let modes = bar.items.iter().find(|item| matches!(&item.option, ToolOption::Choice { items, .. } if items.iter().any(|item| matches!(item.action, UiAction::Invoke { command: CommandId::TransformFree })))).unwrap();
    let ToolOption::Choice { segmented, beside, items, .. } = &modes.option else { panic!("mode choice required") };
    assert!(*segmented);
    assert_eq!(*beside, None);
    assert_eq!(items.len(), 3);
    assert!(serde_json::to_value(&modes.option).unwrap()["Choice"].get("beside").is_none());
}

#[test]
fn slider_bookmarks_round_trip_follow_presets_and_reject_stale_editors() {
    let mut s = session(Platform::Gtk);
    let control = ToolbarControl::BrushSizeSlider;
    let context = s.state().toolbar_context();
    s.dispatch(UiAction::SetToolSetting {
        id: "size".into(),
        value: 64.,
    })
    .unwrap();
    let toggle = s.test_wrap_control(ControlSurface::Toolbar, UiAction::ToggleSliderBookmark { control }).unwrap();
    s.dispatch(toggle.clone()).unwrap();
    let view = s.state().toolbar_component(control).unwrap();
    assert_eq!(view.bookmarks.len(), 1);
    assert_eq!(view.bookmarks[0].value, 64.);
    assert!(view.bookmarks[0].selected);
    let strength=ToolbarControl::BrushStrengthSlider;
    s.dispatch(strength.slider().unwrap().action(0.37)).unwrap();
    let toggle_strength = s.test_wrap_control(ControlSurface::Toolbar, UiAction::ToggleSliderBookmark { control: strength }).unwrap();
    s.dispatch(toggle_strength).unwrap();
    for (control,value) in [(control,64.),(strength,0.37)] {
        let bookmarks=s.state().toolbar_component(control).unwrap().bookmarks;
        assert_eq!(bookmarks.len(),1);assert_eq!(bookmarks[0].value,value);
        assert!(bookmarks[0].selected);
    }
    let saved = serde_json::to_string(&s.state().settings).unwrap();
    let settings: Settings = serde_json::from_str(&saved).unwrap();
    settings.validate().unwrap();
    assert_eq!(
        settings.slider_bookmarks,
        s.state().settings.slider_bookmarks
    );
    assert!(
        s.state()
            .requests
            .iter()
            .any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }))
    );
    s.dispatch(UiAction::SetToolSetting {
        id: "size".into(),
        value: 65.,
    })
    .unwrap();
    assert!(!s.state().toolbar_component(control).unwrap().bookmarks[0].selected);
    s.dispatch(UiAction::SetToolSetting {
        id: "size".into(),
        value: 64.,
    })
    .unwrap();
    s.dispatch(toggle.clone()).unwrap();
    assert!(
        s.state()
            .toolbar_component(control)
            .unwrap()
            .bookmarks
            .is_empty()
    );
    s.dispatch(UiAction::SelectBrush { id: 2 }).unwrap();
    let stale_change = s.dispatch(toggle).unwrap();
    assert_eq!(stale_change.regions, 0);
    assert!(s.state().notice.is_none());
    assert!(
        s.state()
            .toolbar_component(control)
            .unwrap()
            .bookmarks
            .is_empty()
    );
    assert!(s.state().toolbar_component(strength).unwrap().bookmarks.is_empty());
    s.dispatch(UiAction::SelectBrush {id:context.brush}).unwrap();
    assert_eq!(s.state().toolbar_component(strength).unwrap().bookmarks[0].value,0.37);
}

#[test]
fn save_settings_actions_publish_settings_region_through_delta_snapshots() {
    let mut s = session(Platform::Gtk);
    let mut snap = UiSnapshot::from_state(s.state(), UiChange { regions: regions::ALL, ..Default::default() }, 0);
    let mut seq = 1u64;
    for control in [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider] {
        let binding = control.slider().unwrap();
        let change = s.dispatch(UiAction::ToggleSliderBookmark { control }).unwrap();
        assert_ne!(change.regions & regions::SETTINGS, 0, "{control:?} bookmark must dirty SETTINGS");
        snap = snap.publish_session(&mut s, change, seq);
        seq += 1;
        let key = snap.brush.brush.preset.to_string();
        assert_eq!(snap.settings.settings.slider_bookmarks.get(&key).map_or(0, |b| b.values(&binding).len()), 1, "{control:?} bookmark published in delta snapshot");

        let change = s.dispatch(UiAction::ToggleSliderBookmark { control }).unwrap();
        assert_ne!(change.regions & regions::SETTINGS, 0, "{control:?} unbookmark must dirty SETTINGS");
        snap = snap.publish_session(&mut s, change, seq);
        seq += 1;
        assert_eq!(snap.settings.settings.slider_bookmarks.get(&key).map_or(0, |b| b.values(&binding).len()), 0, "{control:?} unbookmark published in delta snapshot");
    }
    let before = snap.settings.settings.phone_swap_sides;
    let change = s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    assert_ne!(change.regions & regions::SETTINGS, 0, "SwapSides must dirty SETTINGS");
    snap = snap.publish_session(&mut s, change, seq);
    assert_eq!(snap.settings.settings.phone_swap_sides, !before);
}

#[test]
fn slider_bookmark_taps_are_nearby_bounded_and_choose_the_closest_mark() {
    for (control, value, neighbor) in [
        (ToolbarControl::BrushSizeSlider, 64., 80.),
        (ToolbarControl::BrushStrengthSlider, 0.5, 0.54),
    ] {
        let numeric = control.slider().unwrap().numeric();
        let fill = |v| numeric.resolve(v, NumericOperation::Format).unwrap().fill;
        let mark = fill(value as f64);
        for travel in [140., 200., 400.] {
            for sign in [-1., 1.] {
                let near = mark + sign * 16. / travel;
                assert_eq!(
                    slider_bookmark_value(control, &[value], near, travel, &Localizer::shared(UiLanguage::English)).unwrap(),
                    value as f64
                );
                let far = mark + sign * 24. / travel;
                assert_ne!(
                    slider_bookmark_value(control, &[value], far, travel, &Localizer::shared(UiLanguage::English)).unwrap(),
                    value as f64
                );
                // The same nearby position remains unsnapped during a drag.
                assert_ne!(
                    slider_bookmark_value(control, &[], near, travel, &Localizer::shared(UiLanguage::English)).unwrap(),
                    value as f64
                );
            }
        }
        assert_eq!(
            slider_bookmark_value(
                control,
                &[value, neighbor],
                fill(neighbor as f64) - 0.001,
                200.
            , &Localizer::shared(UiLanguage::English))
            .unwrap(),
            neighbor as f64
        );
        // A very short track must not turn most of its range into a tap target.
        assert_eq!(
            slider_bookmark_value(control, &[value], mark + 0.14, 40., &Localizer::shared(UiLanguage::English)).unwrap(),
            value as f64
        );
        assert_ne!(
            slider_bookmark_value(control, &[value], mark + 0.16, 40., &Localizer::shared(UiLanguage::English)).unwrap(),
            value as f64
        );
        for travel in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(slider_bookmark_value(control, &[value], mark, travel, &Localizer::shared(UiLanguage::English)).is_err());
        }
        for value in [numeric.min as f32, numeric.max as f32] {
            let position = if value == numeric.min as f32 {
                0.01
            } else {
                0.99
            };
            assert_eq!(
                slider_bookmark_value(control, &[value], position, 200., &Localizer::shared(UiLanguage::English)).unwrap(),
                value as f64
            );
        }
    }
}

#[test]
fn slider_preview_geometry_and_embedded_opacity_are_shared() {
    let size = slider_preview_layout(
        ToolbarControl::BrushSizeSlider,
        TileStyle::Small,
        64.,
        180.,
        1.,
        1.,
     &Localizer::shared(UiLanguage::English))
    .unwrap();
    assert_eq!(size.stamp.width, 64.);
    assert_eq!(size.stamp.y, size.stamp.x);
    assert_eq!(size.viewport, Bounds { x: 0., y: 0., width: 180., height: 180. });
    assert_eq!(size.header_fade, 65. * 36. / 54.);
    assert_eq!(size.header_fade_opacity, 0.5);
    assert_eq!(size.opacity, 1.);
    assert_eq!(size.text, "Size: 64 px");
    let opacity = slider_preview_layout(
        ToolbarControl::BrushStrengthSlider,
        TileStyle::Small,
        0.42,
        180.,
        1.,
        1.,
     &Localizer::shared(UiLanguage::English))
    .unwrap();
    assert_eq!(opacity.text, "Strength: 42 %");
    assert_eq!(opacity.opacity, 1.);
    assert_eq!(
        opacity.stamp,
        slider_preview_layout(
            ToolbarControl::BrushStrengthSlider,
            TileStyle::Small,
            1.,
            180.,
            1.,
            1.
        , &Localizer::shared(UiLanguage::English))
        .unwrap()
        .stamp
    );
    for (style, icon) in [
        (TileStyle::Small, 16.),
        (TileStyle::Medium, 24.),
        (TileStyle::Large, 32.),
        (TileStyle::Labeled, 32.),
    ] {
        let tile = style.size()[1];
        let layout =
            slider_preview_layout(ToolbarControl::BrushStrengthSlider, style, 1., 0., 1., 1., &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(layout.radius, style.corner_radius());
        assert_eq!(
            layout.bookmark,
            Bounds {
                x: layout.side - tile,
                y: 0.,
                width: tile,
                height: tile
            }
        );
        assert_eq!(layout.icon, icon);
        assert_eq!(layout.caption.height, tile);
        assert!(
            layout.caption.width >= 104.,
            "{style:?} leaves room for its value"
        );
        assert_eq!(layout.viewport.y, tile);
        let size =
            slider_preview_layout(ToolbarControl::BrushSizeSlider, style, 64., 0., 1., 1., &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(size.header_fade, 65. * tile / 54., "{style:?} header fade");
        assert!(layout.stamp.y >= tile);
    }
    assert!(slider_bookmark_value(ToolbarControl::BrushSizeSlider, &[], f64::NAN, 200., &Localizer::shared(UiLanguage::English)).is_err());
    assert!(
        slider_preview_layout(
            ToolbarControl::BrushSizeSlider,
            TileStyle::Small,
            f32::INFINITY,
            180.,
            1.,
            1.
        , &Localizer::shared(UiLanguage::English))
        .is_err()
    );
    let invalid = r#"{"size":[64,32],"strength":[]}"#;
    assert!(
        serde_json::from_str::<SliderBookmarks>(invalid)
            .unwrap()
            .validate()
            .is_err()
    );
}

#[test]
fn slider_stamp_plan_uses_completed_writing_contact_and_tool_strength() {
    use layer_core::DefaultBrushPreset as P;
    let mut s = session(Platform::Gtk);
    for preset in [P::Pencil,P::PointyPencil,P::ShadingPencil,P::Charcoal,P::Chalk,P::PastelBlock,P::Crayon] {
        s.dispatch(UiAction::SelectBrush {id:preset as u32}).unwrap();
        let brush = s.engine.configured_brush().clone();
        let pose = brush.contact.unwrap().dry.unwrap().poses[1];
        let (full, extent) = s.stamp_request().unwrap();
        assert!(!full.dabs.is_empty(), "{preset:?}: completed contact");
        assert_eq!(full.shape_strength,None);
        for strength in [0.,0.37,1.] {
            let mut edited=brush.clone();edited.flow=strength;edited.opacity=0.42;
            s.engine.set_brush(edited).unwrap();
            let (request, actual_extent)=s.stamp_request().unwrap();
            assert_eq!((request.bounds,actual_extent),(full.bounds,extent),"{preset:?}: zero Strength retains geometry");
            assert_eq!(request.style.opacity,0.42);
            assert_eq!(request.style.contact.unwrap().pressure_gain,brush.contact.unwrap().pressure_gain);
            assert_eq!(request.dabs.len(),if strength==0. {0} else {full.dabs.len()});
            for dab in request.dabs {
                assert_eq!(dab.center,Point{x:0.,y:0.});
                assert_eq!(dab.motion,[0.;2]);
                assert_eq!(dab.radii,pose.radii.map(|r|r*brush.diameter*0.5));
                assert_eq!(dab.contact[1..],pose.relief);
                assert!((dab.contact[0]-brush.contact.unwrap().pressure_gain*strength).abs()<1e-6);
                assert_eq!((dab.flow,dab.material[3]),(1.,1.));
            }
        }
    }
    for (preset,shape_only) in [(P::Paintbrush,false),(P::Eraser,true),(P::Smudge,true),
        (P::CloneStamp,true),(P::HealingBrush,true),(P::SpotHealingBrush,true),(P::LiquifyPush,true)] {
        s.dispatch(UiAction::SelectBrush {id:preset as u32}).unwrap();
        for strength in [0.,0.37] {
            s.dispatch(ToolbarNumericBinding::BrushStrength.action(strength)).unwrap();
            let (request,extent)=s.stamp_request().unwrap();
            assert_eq!(request.shape_strength,shape_only.then_some(strength),"{preset:?}");
            assert!(extent.is_finite() && extent>0. && request.bounds.max.x>request.bounds.min.x);
        }
    }
}

#[test]
fn slider_stamp_plan_accepts_every_builtin_tool_context() {
    let mut s=session(Platform::Gtk);
    let english=Localizer::shared(UiLanguage::English);
    let choices=brush_catalog().collect::<Vec<_>>();
    let mut actual=choices.iter().map(|choice|choice.id).collect::<Vec<_>>();
    let mut expected=DefaultBrushPreset::ALL.into_iter().map(|preset|preset as u32).filter(|&id|!crate::tools::is_retired(id)).collect::<Vec<_>>();
    actual.sort_unstable();expected.sort_unstable();
    assert_eq!(actual,expected);
    for preset in DefaultBrushPreset::ALL {
        let choice=crate::tools::brush_choice_localized(preset as u32,&english).unwrap();
        s.dispatch(UiAction::SelectBrush{id:choice.id}).unwrap();
        assert_eq!((s.state().toolbar_context().brush,s.state().brush.tool),(choice.id,crate::tools::tool(choice.id)));
        let brush=s.engine.configured_brush();brush.validate().unwrap();
        let strength=ToolbarNumericBinding::BrushStrength.field(s.state()).map(|field|field.value);
        let colourless=brush.execution==layer_core::BrushExecution::Watercolor && brush.wet_mix.dilution>=1.;
        assert_eq!(strength.is_some_and(|strength|strength>0.),!colourless,"{}: default Strength",choice.label);
        let (request,extent)=s.stamp_request().unwrap();
        assert!(!request.bounds.is_empty() && extent.is_finite() && extent>0.,"{}: footprint",choice.label);
        assert!([request.bounds.min.x,request.bounds.min.y,request.bounds.max.x,request.bounds.max.y]
            .into_iter().all(f32::is_finite),"{}: finite bounds",choice.label);
        assert!(!request.dabs.is_empty() && request.dabs.len()<=64,"{}: {} contacts",choice.label,request.dabs.len());
        assert!((0.0..=1.0).contains(&request.style.opacity));
        assert_eq!((request.style.tip,request.style.execution),(brush.tip.clone(),brush.execution));
        let shape_only=matches!(crate::tools::tool(choice.id),Tool::Eraser|Tool::Blend|Tool::Liquify|Tool::Clone|Tool::Heal|Tool::SpotHeal)||brush.moves_paint_only();
        assert_eq!(request.shape_strength,strength.filter(|_|shape_only),"{}: tool semantics",choice.label);
        for dab in request.dabs {
            assert!(dab.radii.into_iter().all(|r|r>0.));
            assert!([dab.center.x,dab.center.y,dab.flow,dab.hardness].into_iter()
                .chain(dab.radii).chain(dab.rotation).chain(dab.motion).chain(dab.color_rgba_linear)
                .chain(dab.texture_sign).chain(dab.material).chain(dab.previous).chain(dab.contact)
                .chain(dab.previous_contact).all(f32::is_finite),"{}: finite contact",choice.label);
        }
    }
}

#[test]
fn slider_stamp_coalesces_full_brush_keys_and_rejects_stale_owners() {
    let mut s=UiSession::blank(StampRecorder::default(),[1000,1000],Platform::Gtk).unwrap();
    let context=s.state().toolbar_context();
    assert!(s.toolbar_stamp(context,None).unwrap().is_none());
    let first=s.renderer_mut().requests[0].0;
    let pixels=s.renderer_mut().complete(first,7);
    let ready=s.toolbar_stamp(context,None).unwrap().unwrap();
    assert!(!ready.pending);
    assert_eq!(ready.alpha.as_ptr(),pixels,"GPU reply allocation moves to the client");
    assert_eq!((ready.request_id,ready.width,ready.height,ready.alpha.as_slice()),(first,2,2,&[7;4][..]));
    let unchanged=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert_eq!((unchanged.request_id,unchanged.width,unchanged.extent),(first,ready.width,ready.extent));
    assert!(!unchanged.pending && unchanged.alpha.is_empty(),"completed pixels are delivered once");
    assert_eq!(s.renderer_mut().requests.len(),1);
    let mut brush=s.engine.configured_brush().clone();
    brush.contact=None;
    brush.tip=layer_core::BrushTip::Mask(AssetId::from("preview-test"));
    s.engine.set_brush(brush.clone()).unwrap();
    let pending=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert!(pending.pending && pending.alpha.is_empty());
    assert_eq!((pending.request_id,pending.extent),(first,ready.extent));
    assert_eq!(s.renderer_mut().requests[1].1.style.tip,brush.tip);
    let second=s.renderer_mut().requests[1].0;
    brush.tip=layer_core::BrushTip::AnalyticEllipse;
    brush.grain=Some(layer_core::BrushGrain::paper(0.5));
    s.engine.set_brush(brush.clone()).unwrap();
    let pending=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert!(pending.pending && pending.alpha.is_empty());
    assert_eq!(pending.request_id,first);
    assert_eq!(s.renderer_mut().requests.len(),2,"one request in flight");
    s.renderer_mut().complete(second,11);
    let intermediate=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert!(intermediate.pending);
    assert_eq!((intermediate.request_id,intermediate.alpha.as_slice()),(second,&[11;4][..]));
    assert_eq!(s.renderer_mut().requests[2].1.style.grain,brush.grain);
    let paper=s.engine.document().paper(None);
    assert_eq!(s.renderer_mut().requests[2].1.style.paper.as_ref().map(|paper|paper.surface.as_ref()),Some(&paper));
    let third=s.renderer_mut().requests[2].0;
    s.dispatch(UiAction::SelectBrush{id:layer_core::DefaultBrushPreset::Charcoal as u32}).unwrap();
    let next=s.state().toolbar_context();
    assert_ne!(next,context);
    s.renderer_mut().complete(third,19);
    assert_eq!(s.toolbar_stamp(context,Some(second)).err().unwrap(),"Obsolete brush preview");
    assert!(s.toolbar_stamp(next,None).unwrap().is_none(),"old context never presents its completed image");
    let fourth=s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(fourth,23);
    assert!(!s.toolbar_stamp(next,None).unwrap().unwrap().pending);
    s.replace_renderer(StampRecorder::default()).unwrap();
    assert!(s.toolbar_stamp(next,Some(fourth)).unwrap().is_none(),"replacement GPU discards cached pixels");
    assert_eq!(s.renderer_mut().requests.len(),1);
    assert!(s.renderer_mut().requests[0].0>fourth,"replacement does not reuse request identity");
}

#[test]
fn a_shown_dab_keeps_its_own_extent_until_its_new_shape_arrives() {
    let mut s=UiSession::blank(StampRecorder::default(),[1000,1000],Platform::Gtk).unwrap();
    let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    s.engine.set_brush(brush.clone()).unwrap();
    let context=s.state().toolbar_context();
    assert!(s.toolbar_stamp(context,None).unwrap().is_none());
    let (first,shown)=(s.renderer_mut().requests[0].0,s.stamp_request().unwrap().1);
    s.renderer_mut().complete(first,7);
    assert_eq!(s.toolbar_stamp(context,None).unwrap().unwrap().extent,shown);
    brush.shape.size_jitter=1.;
    s.engine.set_brush(brush).unwrap();
    let varied=s.stamp_request().unwrap().1;
    assert!((varied-shown).abs()>0.01,"{shown} {varied}");
    let pending=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert!(pending.pending && pending.request_id==first && pending.extent==shown,"the shown image keeps its own extent");
    let second=s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(second,9);
    assert_eq!(s.toolbar_stamp(context,Some(first)).unwrap().unwrap().extent,varied);
}

#[test]
fn size_preview_shows_the_tip_at_its_on_screen_size_for_the_current_zoom() {
    let mut s=UiSession::blank(StampRecorder::default(),[1000,1000],Platform::Gtk).unwrap();
    s.set_viewport([500.,500.],[1000,1000]).unwrap();
    s.state.camera.zoom=3.;
    let context=s.state().toolbar_context();
    assert!(s.toolbar_stamp(context,None).unwrap().is_none());
    let first=s.renderer_mut().requests[0].0;
    s.renderer_mut().complete(first,7);
    let stamp=s.toolbar_stamp(context,None).unwrap().unwrap();
    assert_eq!(stamp.view_scale,1.5);
    let size=|stamp:&BrushStamp|slider_preview_layout(ToolbarControl::BrushSizeSlider,TileStyle::Small,40.,180.,
        stamp.extent,stamp.view_scale,&Localizer::shared(UiLanguage::English)).unwrap().stamp.width;
    assert_eq!(size(&stamp),40.*stamp.extent*1.5);
    s.state.camera.zoom=0.5;
    let zoomed_out=s.toolbar_stamp(context,Some(first)).unwrap().unwrap();
    assert!(zoomed_out.alpha.is_empty() && !zoomed_out.pending && zoomed_out.view_scale==0.25);
    assert_eq!(s.renderer_mut().requests.len(),1,"zoom reuses the rendered tip");
    assert_eq!(size(&zoomed_out),40.*stamp.extent*0.25);
}

#[test]
fn slider_stamp_retries_admission_errors_and_mismatched_replies() {
    let mut s=UiSession::blank(StampRecorder{accepts:false,..Default::default()},[1000,1000],Platform::Gtk).unwrap();
    let context=s.state().toolbar_context();
    for _ in 0..2 {assert!(s.toolbar_stamp(context,None).unwrap().is_none());}
    assert_eq!(s.renderer_mut().requests.iter().map(|r|r.0).collect::<Vec<_>>(),[1,1]);
    s.renderer_mut().accepts=true;s.renderer_mut().error=true;
    assert_eq!(s.toolbar_stamp(context,None).err().unwrap(),"stamp request failed");
    s.renderer_mut().error=false;
    assert!(s.toolbar_stamp(context,None).unwrap().is_none());
    s.renderer_mut().reply=Some(Err(layer_render::BackendError("stamp readback failed")));
    assert_eq!(s.toolbar_stamp(context,None).err().unwrap(),"stamp readback failed");
    assert!(s.toolbar_stamp(context,None).unwrap().is_none());
    let id=s.renderer_mut().requests.last().unwrap().0;
    assert_eq!(id,2);
    let in_flight=s.renderer_mut().requests.len();
    s.renderer_mut().complete(id-1,29);
    assert!(s.toolbar_stamp(context,None).unwrap().is_none(),"mismatched reply is never cached");
    assert_eq!(s.renderer_mut().requests.len(),in_flight,"old reply cannot replace the active request");
    s.renderer_mut().complete(id,31);
    let ready=s.toolbar_stamp(context,None).unwrap().unwrap();
    assert!(!ready.pending);
    assert_eq!((ready.request_id,s.renderer_mut().requests.len()),(id,in_flight));
    assert_eq!(ready.alpha.as_slice(),&[31;4]);
    assert!(s.toolbar_stamp(context,Some(id)).unwrap().unwrap().alpha.is_empty());
    let count=s.renderer_mut().requests.len();
    let reopened=s.toolbar_stamp(context,None).unwrap().unwrap();
    assert!(reopened.pending && reopened.alpha.is_empty(),"reopened popup needs a new image");
    assert_eq!(s.renderer_mut().requests.len(),count+1);
    let new_id=s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(new_id,37);
    let current=s.toolbar_stamp(context,Some(id)).unwrap().unwrap();
    assert!(!current.pending && current.alpha==[37;4]);
    let missed=s.toolbar_stamp(context,Some(id)).unwrap().unwrap();
    assert!(missed.pending && missed.alpha.is_empty(),"client with a missed result retries");
    assert_eq!(s.renderer_mut().requests.len(),count+2);
}

#[test]
fn toolbar_brush_metadata_updates_while_raster_backing_is_pending() {
    for platform in Platform::ALL {
        for wrapped in [false, true] {
            let mut s = session(platform);
            let checkpoint = s.engine.checkpoint();
            s.renderer_mut().settling = true;
            assert!(s.engine.raster_backing_pending());
            for value in [13.5, 62., 174.] {
                let action = if wrapped {
                    s.test_wrap_control(ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "size".into(), value }).unwrap()
                } else {
                    UiAction::SetToolSetting { id: "size".into(), value }
                };
                s.dispatch(action).unwrap();
                assert_eq!(s.state().brush.diameter, value, "{platform:?}, wrapped={wrapped}");
                assert_eq!(s.engine.configured_brush().diameter, value);
                assert!(s.deferred_edits.is_empty());
                assert_eq!(s.engine.checkpoint(), checkpoint);
            }
        }
    }
}

#[test]
fn dab_settings_change_the_brush_stamp_wherever_a_brush_has_them() {
    let same = |a: &layer_render::BrushStampRequest, b: &layer_render::BrushStampRequest|
        layer_render::DabStyle { spacing: b.style.spacing, ..a.style.clone() } == b.style && a.dabs == b.dabs && a.shape_strength == b.shape_strength;
    let mut s = session(Platform::Gtk);
    let mut seen = std::collections::BTreeSet::new();
    for id in DefaultBrushPreset::ALL.map(|preset| preset as u32) {
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        let (before, _) = s.stamp_request().unwrap();
        for control in s.state().tool_settings.clone() {
            let n = &control.numeric;
            let other = if (control.value as f64) < (n.min + n.max) * 0.5 { n.max } else { n.min } as f32;
            s.dispatch(UiAction::SetToolSetting { id: control.id.into(), value: other }).unwrap();
            let changed = !same(&before, &s.stamp_request().unwrap().0);
            s.dispatch(UiAction::SetToolSetting { id: control.id.into(), value: control.value }).unwrap();
            let nothing_yet = control.id == "flow" && before.dabs[0].flow == 0.;
            if crate::tool_settings::shapes_dab(control.id) && control.id != "angle" && !nothing_yet {
                assert!(changed, "{} changes the stamp of brush {}", control.id, id);
            }
            if crate::tool_settings::shapes_dab(control.id) && changed {
                seen.insert(control.id);
            }
            if matches!(control.id, "spacing" | "smoothing_strength") {
                assert!(!changed, "{} leaves a single dab alone", control.id);
            }
        }
    }
    assert!(["size", "flow", "strength", "opacity", "hardness", "angle", "grain_depth", "material_hardness"].iter().all(|id| seen.contains(id)), "{seen:?}");
}


#[test]
fn short_sliders_reclaim_readouts_without_changing_the_saved_preference() {
    for tile in [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled] {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let vertical = axis == Axis::Vertical;
            let [w, h] = tile.size();
            let threshold = 4. * if vertical { h } else { w };
            let style = ToolbarSliderStyle { show_value: true, expand: true };
            for extent in [0., 4., threshold - 1., threshold, threshold + 100., threshold - 1.] {
                let (width, height) = if vertical { (w, extent) } else { (extent, h) };
                let layout = toolbar_slider_styled_layout(width, height, axis, tile, style, true);
                assert_eq!(layout.show_value, extent >= threshold);
                let hidden = toolbar_slider_styled_layout(width, height, axis, tile, ToolbarSliderStyle { show_value: false, ..style }, true);
                assert!(!hidden.show_value);
                if extent < threshold { assert_eq!(layout, hidden); }
                for part in [layout.cap, layout.track] { assert!(part.width >= 0. && part.height >= 0.); }
            }
        }
    }
}

#[test]
fn slider_stamp_retains_ordered_results_until_the_final_value_is_exact() {
    for platform in Platform::ALL {
        for cached in [false, true] {
            let mut s = UiSession::blank(StampRecorder::default(), [1000, 1000], platform).unwrap();
            s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.25 }).unwrap();
            let context = s.state().toolbar_context();
            let checkpoint = s.engine.checkpoint();
            assert!(s.toolbar_stamp(context, None).unwrap().is_none());
            let first = s.renderer_mut().requests.last().unwrap().0;
            let mut accepted = Vec::new();
            let known = if cached {
                s.renderer_mut().complete(first, 7);
                let image = s.toolbar_stamp(context, None).unwrap().unwrap();
                assert!(!image.pending && image.alpha == [7; 4]);
                accepted.push(image.request_id);
                Some(first)
            } else { None };
            s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.5 }).unwrap();
            let pending = s.toolbar_stamp(context, known).unwrap();
            if cached {
                let pending = pending.unwrap();
                assert!(pending.pending && pending.alpha.is_empty());
                assert_eq!(pending.request_id, first);
            } else { assert!(pending.is_none()); }
            let intermediate = s.renderer_mut().requests.last().unwrap().clone();
            s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 1. }).unwrap();
            assert_eq!(s.state().toolbar_context(), context);
            assert_eq!(ToolbarNumericBinding::BrushStrength.field(s.state()).unwrap().value, 1.);
            let requests = s.renderer_mut().requests.len();
            for _ in 0..3 {
                let pending = s.toolbar_stamp(context, known).unwrap();
                if cached {
                    let pending = pending.unwrap();
                    assert!(pending.pending && pending.alpha.is_empty());
                    assert_eq!(pending.request_id, first);
                } else { assert!(pending.is_none()); }
                assert_eq!(s.renderer_mut().requests.len(), requests, "one request remains in flight");
            }
            s.renderer_mut().complete(intermediate.0, 11);
            let delivered = s.toolbar_stamp(context, known).unwrap().unwrap();
            assert!(delivered.pending, "{platform:?}, cached={cached}: newest accepted result remains visible while the final value renders");
            assert_eq!((delivered.request_id, delivered.alpha.as_slice()), (intermediate.0, &[11; 4][..]));
            accepted.push(delivered.request_id);
            let current = s.renderer_mut().requests.last().unwrap().clone();
            assert!(current.0 > intermediate.0);
            assert_ne!(current.1.dabs, intermediate.1.dabs);
            let (expected, extent) = s.stamp_request().unwrap();
            assert_eq!(current.1.style, expected.style);
            assert_eq!(current.1.dabs, expected.dabs);
            assert_eq!(current.1.bounds, expected.bounds);
            assert_eq!(current.1.shape_strength, expected.shape_strength);
            let requests = s.renderer_mut().requests.len();
            for _ in 0..3 {
                let pending = s.toolbar_stamp(context, Some(intermediate.0)).unwrap().unwrap();
                assert!(pending.pending && pending.alpha.is_empty());
                assert_eq!(pending.request_id, intermediate.0);
                assert_eq!(s.renderer_mut().requests.len(), requests);
            }
            s.renderer_mut().complete(current.0, 211);
            let delivered = s.toolbar_stamp(context, Some(intermediate.0)).unwrap().unwrap();
            assert!(!delivered.pending);
            assert_eq!((delivered.request_id, delivered.alpha.as_slice()), (current.0, &[211; 4][..]));
            assert_eq!(delivered.extent, extent);
            accepted.push(delivered.request_id);
            assert!(accepted.windows(2).all(|ids| ids[0] < ids[1]));
            for old in [first, intermediate.0] {
                s.renderer_mut().complete(old, 29);
                let retained = s.toolbar_stamp(context, Some(current.0)).unwrap().unwrap();
                assert_eq!(retained.request_id, current.0, "late old replies cannot replace the displayed result");
                assert!(!retained.pending && retained.alpha.is_empty());
                assert_eq!(s.renderer_mut().requests.len(), requests, "the exact final value needs no new request");
            }
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }
}

#[test]
fn fixed_phone_sliders_use_the_whole_track_without_grips() {
    for (width, height, axis) in [(147.25, 47.75, Axis::Horizontal), (31.71875, 98.65625, Axis::Vertical)] {
        let style = ToolbarSliderStyle::default();
        let phone = toolbar_slider_styled_layout(width, height, axis, TileStyle::Small, style, false);
        assert_eq!(phone.track, Bounds { width, height, ..Bounds::default() });
        assert_eq!(if axis == Axis::Horizontal { phone.cap.width } else { phone.cap.height }, 0.);
        let desktop = toolbar_slider_styled_layout(width, height, axis, TileStyle::Small, style, true);
        let (leading, trailing) = if axis == Axis::Horizontal {
            (desktop.track.x, width - desktop.track.x - desktop.track.width)
        } else { (desktop.track.y, height - desktop.track.y - desktop.track.height) };
        assert_eq!((leading, trailing), (8., 8.));
    }
}

fn normalized_component_schema(component: &ToolbarComponentView) -> serde_json::Value {
    fn strip_copy(node: &mut serde_json::Value) {
        match node {
            serde_json::Value::Object(map) => {
                if map.contains_key("group_id") && map.contains_key("group") {
                    map.remove("group");
                }
                for key in ["label", "title", "tooltip", "description", "disabled_reason", "hint"] {
                    map.remove(key);
                }
                for value in map.values_mut() {
                    strip_copy(value);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    strip_copy(item);
                }
            }
            _ => {}
        }
    }
    let mut key = serde_json::to_value(component).unwrap();
    if let Some(root) = key.as_object_mut() {
        root.remove("value_label");
        root.remove("bookmarks");
        if let Some(numeric) = root.get_mut("numeric").and_then(serde_json::Value::as_object_mut) {
            numeric.insert("value".into(), serde_json::json!(0.0));
        }
        if let Some(options) = root.get_mut("options").and_then(serde_json::Value::as_array_mut) {
            for option in options {
                if let Some(numeric) = option.get_mut("Numeric").and_then(serde_json::Value::as_object_mut) {
                    numeric.insert("value".into(), serde_json::json!(0.0));
                }
                if let Some(bounds) = option
                    .get_mut("Range")
                    .and_then(|r| r.get_mut("bounds"))
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for bound in bounds {
                        if let Some(obj) = bound.as_object_mut() {
                            obj.insert("value".into(), serde_json::json!(0.0));
                        }
                    }
                }
                for kind in ["Choice", "Checklist"] {
                    if let Some(items) = option
                        .get_mut(kind)
                        .and_then(|c| c.get_mut("items"))
                        .and_then(serde_json::Value::as_array_mut)
                    {
                        for item in items {
                            if let Some(obj) = item.as_object_mut() {
                                obj.insert("selected".into(), serde_json::json!(false));
                            }
                        }
                    }
                }
                if let Some(state) = option
                    .get_mut("Action")
                    .and_then(|a| a.get_mut("state"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    state.insert("selected".into(), serde_json::json!(false));
                    state.insert("enabled".into(), serde_json::json!(true));
                }
            }
        }
    }
    strip_copy(&mut key);
    key
}

#[test]
fn windows_and_apple_hosts_keep_stable_toolbar_option_schemas_during_scrubs() {
    use layer_core::DefaultBrushPreset as P;

    for platform in [Platform::Windows, Platform::Mac, Platform::Ios] {
        let mut s = session(platform);
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Photographer.layout(platform),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();

        for preset in [P::GPen, P::Bright, P::Spray] {
            s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();

            let options_before = s.state().toolbar_component(ToolbarControl::TOOL_OPTIONS).unwrap();
            let slider_before = s.state().toolbar_component(ToolbarControl::BrushSizeSlider).unwrap();
            let options_schema_before = normalized_component_schema(&options_before);
            let slider_schema_before = normalized_component_schema(&slider_before);

            let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
            let mut next_cid = 1u64;
            let mut scrub = |s: &mut UiSession<Recorder>, value: f32| {
                let cid = UiSession::<Recorder>::test_contact_id(next_cid);
                next_cid += 1;
                let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id: 0 };
                s.dispatch(ControlInput::down(size_ref, cid, 0, sz(ContactPhase::Down, s.engine.configured_brush().diameter))).unwrap();
                s.dispatch(ControlInput::moved(cid, sz(ContactPhase::Move, value))).unwrap();
                let options_mid = s.state().toolbar_component(ToolbarControl::TOOL_OPTIONS).unwrap();
                let slider_mid = s.state().toolbar_component(ToolbarControl::BrushSizeSlider).unwrap();
                assert_eq!(
                    normalized_component_schema(&options_mid),
                    options_schema_before,
                    "{platform:?} {preset:?}: ToolOptions schema changed on size={value}"
                );
                assert_eq!(
                    normalized_component_schema(&slider_mid),
                    slider_schema_before,
                    "{platform:?} {preset:?}: BrushSizeSlider schema changed on size={value}"
                );
                s.dispatch(ControlInput::up(cid, sz(ContactPhase::Up, value))).unwrap();
            };

            let default_size = s.engine.configured_brush().diameter;
            scrub(&mut s, 37.0);
            scrub(&mut s, 85.0);
            scrub(&mut s, default_size);
        }
    }

    let mut gtk = session(Platform::Gtk);
    gtk.dispatch(UiAction::SelectBrush { id: P::Airbrush as u32 }).unwrap();
    let size = gtk.state().tool_settings.iter().find(|setting| setting.id == "size").unwrap();
    assert_eq!(size.details.inputs, [crate::PenInput::Pressure]);
    assert_eq!(size.details.pen_tooltip.as_ref(), "Pressure");
    assert_eq!(size.details.description.as_ref(), "How wide each stroke is, in pixels.");
    let hardness = gtk.state().tool_settings.iter().find(|setting| setting.id == "hardness").unwrap();
    assert!(hardness.details.inputs.is_empty() && !hardness.details.dynamics.is_empty() && hardness.details.pen_tooltip.as_ref() == "Pen dynamics",
        "a row that can follow the pen carries its pop-up amounts, so the Tool panel shows the pen-plus");
    assert!(gtk.state().tool_settings.iter().find(|setting| setting.id == "smoothing_strength").is_some_and(|smoothing| smoothing.details.dynamics.is_empty()),
        "a row that can't follow the pen offers no pen");
    assert!(!gtk.state().brush_changed);
    gtk.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    assert!(gtk.state().brush_changed, "Edit Brush… is marked while the brush has changes");
    gtk.dispatch(UiAction::Invoke { command: CommandId::ResetBrush }).unwrap();
    assert!(!gtk.state().brush_changed);
    assert!(gtk.state().key_settings.as_ref().is_some_and(|keys| keys.contains(&"smoothing_strength")));
    gtk.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 85.0 }).unwrap();
    assert!(gtk.state().tool_set.subtools.iter().all(|item| !item.changed));
    gtk.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    assert!(gtk.state().tool_set.subtools.iter().any(|item| item.selected && item.changed));
    gtk.dispatch(UiAction::Layer {
        action: LayerAction::Tool {
            tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline },
        },
    })
    .unwrap();
    let width = gtk.state().tool_settings.iter().find(|setting| setting.id == "size").unwrap();
    assert!(width.details.inputs.is_empty());
}

#[test]
fn alpha_lock_clip_swap_colors_and_previous_tool_tiles_track_state_and_run() {
    use crate::{KeyChord, Modifiers, ToolbarControl as C};
    let mut s = session(Platform::Gtk);
    let controls = [C::AlphaLock, C::ClipToLayerBelow, C::SwapColors, C::PreviousTool];
    let catalog = crate::customization::tool_catalog(Platform::Gtk);
    for control in controls {
        assert!(catalog.iter().any(|choice| choice.control == control), "{control:?} in toolbar catalog");
        let encoded = serde_json::to_string(&control).unwrap();
        assert_eq!(serde_json::from_str::<C>(&encoded).unwrap(), control);
    }

    let panel = s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Quick", &controls)).unwrap();
    let tile_id = |s: &UiSession<Recorder>, control: C| {
        s.state.workspace.layout.panel(panel).unwrap().tiles().iter().find(|t| t.control == control).unwrap().id
    };
    let tile_view = |s: &UiSession<Recorder>, control: C| {
        let snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
        snap.toolbar_tile(panel, tile_id(s, control), control).unwrap().clone()
    };

    assert_eq!((tile_view(&s, C::AlphaLock).enabled, tile_view(&s, C::AlphaLock).choice.selected), (true, false));
    assert_eq!((tile_view(&s, C::ClipToLayerBelow).enabled, tile_view(&s, C::ClipToLayerBelow).choice.selected), (false, false));
    assert_eq!((tile_view(&s, C::SwapColors).enabled, tile_view(&s, C::SwapColors).choice.selected), (true, false));
    assert!(!tile_view(&s, C::PreviousTool).enabled);

    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::AlphaLock) }).unwrap();
    assert!(tile_view(&s, C::AlphaLock).choice.selected);
    assert!(s.state.layer_tools.editing_layer.as_ref().unwrap().alpha_locked);
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::AlphaLock) }).unwrap();
    assert!(!tile_view(&s, C::AlphaLock).choice.selected);

    s.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    assert_eq!((tile_view(&s, C::ClipToLayerBelow).enabled, tile_view(&s, C::ClipToLayerBelow).choice.selected), (true, false));
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::ClipToLayerBelow) }).unwrap();
    assert!(tile_view(&s, C::ClipToLayerBelow).choice.selected);
    assert!(s.state.layer_tools.attachment.checked);
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::ClipToLayerBelow) }).unwrap();
    assert!(!tile_view(&s, C::ClipToLayerBelow).choice.selected);

    let fg_before = s.state.colors.foreground;
    let bg_before = s.state.colors.background;
    assert_ne!(fg_before, bg_before);
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::SwapColors) }).unwrap();
    assert_eq!(s.state.colors.foreground, bg_before);
    assert_eq!(s.state.colors.background, fg_before);
    assert!(tile_view(&s, C::SwapColors).tooltip.contains('X'), "default shortcut shown in tooltip");

    let start_preset = s.state.brush.preset;
    s.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
    assert!(tile_view(&s, C::PreviousTool).enabled);
    assert_eq!(s.state.brush.tool, Tool::Eraser);
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::PreviousTool) }).unwrap();
    assert_eq!(s.state.brush.preset, start_preset);
    s.dispatch(UiAction::ActivateTile { panel, tile: tile_id(&s, C::PreviousTool) }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Eraser);

    let mut settings = s.state.settings.clone();
    settings.shortcuts.insert(
        "layer.alpha_lock".into(),
        vec![KeyChord::new("k", Modifiers { command: false, shift: true, alt: true })],
    );
    s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    assert!(tile_view(&s, C::AlphaLock).tooltip.contains("Shift+Alt+K"));
}

#[test]
fn strength_step_keys_follow_the_strength_slider_across_brush_engines() {
    use crate::{KeyChord, Modifiers, ToolbarNumericBinding};
    let mut s = session(Platform::Gtk);
    let defs: Vec<_> = crate::shortcut_definitions(Platform::Gtk).collect();
    let dec = defs.iter().find(|d| d.id == "tool_setting.strength.decrease").expect("decrease strength shortcut");
    let inc = defs.iter().find(|d| d.id == "tool_setting.strength.increase").expect("increase strength shortcut");
    assert!(dec.repeat && inc.repeat);

    let cases = [
        (DefaultBrushPreset::Pencil, "flow"),
        (DefaultBrushPreset::WatercolorWash, "watercolor_strength"),
        (DefaultBrushPreset::LiquifyPush, "strength"),
    ];
    for (preset, expected_id) in cases {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        let slider = ToolbarNumericBinding::BrushStrength.field(&s.state).expect("strength slider active");
        assert_eq!(slider.id, expected_id, "{preset:?}");
        s.dispatch(UiAction::SetBrushStrength { value: 0.50 }).unwrap();
        let before = ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap().value;
        assert!((before - 0.50).abs() < 1e-4, "{preset:?}");

        s.dispatch(UiAction::StepToolSetting { id: "strength".into(), steps: -10. }).unwrap();
        let lower = ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap().value;
        assert!((lower - 0.40).abs() < 1e-4, "{preset:?}: expected 0.40, got {lower}");

        s.dispatch(UiAction::StepToolSetting { id: "strength".into(), steps: 10. }).unwrap();
        let raised = ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap().value;
        assert!((raised - 0.50).abs() < 1e-4, "{preset:?}: expected 0.50, got {raised}");
    }

    let mut settings = s.state.settings.clone();
    let dec_key = KeyChord::new("j", Modifiers { command: false, shift: true, alt: true });
    let inc_key = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
    settings.shortcuts.insert("tool_setting.strength.decrease".into(), vec![dec_key.clone()]);
    settings.shortcuts.insert("tool_setting.strength.increase".into(), vec![inc_key.clone()]);
    s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    s.dispatch(UiAction::SetBrushStrength { value: 0.60 }).unwrap();
    let press = |s: &mut UiSession<Recorder>, chord: &KeyChord| {
        let modifiers = Modifiers { command: chord.command, shift: chord.shift, alt: chord.alt };
        s.input(crate::UiInput::Key { key: chord.key.clone(), latin: None, pressed: true, repeat: false, modifiers, editing: false, divider: None }).unwrap();
        s.input(crate::UiInput::Key { key: chord.key.clone(), latin: None, pressed: false, repeat: false, modifiers, editing: false, divider: None }).unwrap();
    };
    press(&mut s, &dec_key);
    assert!((ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap().value - 0.50).abs() < 1e-4);
    press(&mut s, &inc_key);
    assert!((ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap().value - 0.60).abs() < 1e-4);

    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    assert!(ToolbarNumericBinding::BrushStrength.field(&s.state).is_none());
    assert!(s.step_tool_setting_target("strength").is_none());
    assert!(s.dispatch(UiAction::StepToolSetting { id: "strength".into(), steps: 10. }).is_err());
    assert!(!s.command_catalog().iter().find(|e| e.id == "tool_setting.strength.increase").unwrap().enabled);
}
