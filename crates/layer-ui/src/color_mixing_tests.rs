#[test]
fn color_mixing_is_a_tool_option_of_mixing_brushes_kept_per_brush() {
    use layer_core::ColorMixSpace;
    let mixing = crate::tool_settings::COLOR_MIXING_COMMANDS;
    let shown = |s: &UiSession<Recorder>| {
        s.state.tool_actions.iter().filter(|a| a.group() == Some(ToolActionGroup::ColorMixing)).map(|a| a.command).collect::<Vec<_>>()
    };
    let mixing_space = |s: &UiSession<Recorder>| s.engine.configured_brush().wet_mix.mix_space;
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    assert!(shown(&s).is_empty());
    for command in mixing {
        assert!(!s.command(command).enabled);
        assert_eq!(
            s.dispatch(UiAction::Invoke { command }).unwrap_err(),
            "Choose a brush that mixes paint first"
        );
    }
    for preset in [
        DefaultBrushPreset::WetRound,
        DefaultBrushPreset::Smudge,
        DefaultBrushPreset::NaturalBlender,
        DefaultBrushPreset::BristleBlender,
        DefaultBrushPreset::PainterlyBlender,
        DefaultBrushPreset::CombBlender,
    ] {
        s.select_brush(preset as u32).unwrap();
        assert_eq!(shown(&s), mixing, "{preset:?}");
        assert!(s.command(CommandId::ColorMixPaint).selected, "{preset:?} mixes in Paint by default");
    }
    s.select_brush(DefaultBrushPreset::Blur as u32).unwrap();
    assert_eq!(shown(&s), mixing);
    assert!(s.command(CommandId::ColorMixOklab).selected, "Blur mixes in Oklab by default");
    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    assert!(shown(&s).is_empty(), "Watercolor has no Color mixing");
    let blender = DefaultBrushPreset::NaturalBlender as u32;
    s.select_brush(blender).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixClassic }).unwrap();
    assert_eq!(mixing_space(&s), ColorMixSpace::Classic);
    assert_eq!(mixing.map(|c| s.command(c).selected), [false, false, false, true]);
    assert!(!s.engine.can_undo(), "brush options are not document edits");
    assert!(s.state.tool_options().iter().any(|o| matches!(o,
        ToolOption::Choice { id: "color-mixing", label, segmented: true, items, .. }
            if label.as_ref() == "Color mixing" && items.len() == 4 && items[3].selected
                && items.iter().map(|i| i.label.as_ref()).collect::<Vec<_>>()
                    == ["Pigment (Kubelka–Munk)", "Oklab", "Linear light", "Gamma-encoded RGB"])));
    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    assert!(shown(&s).is_empty(), "only the brush tool shows brush options");
    s.select_brush(DefaultBrushPreset::WetRound as u32).unwrap();
    assert_eq!(mixing_space(&s), ColorMixSpace::Paint, "each brush keeps its own choice");

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(serde_json::from_str(&saved).unwrap()).unwrap();
    reopened.select_brush(blender).unwrap();
    assert_eq!(mixing_space(&reopened), ColorMixSpace::Classic);
    reopened.dispatch(UiAction::Invoke { command: CommandId::ColorMixLinear }).unwrap();
    assert_eq!(mixing_space(&reopened), ColorMixSpace::LinearRgb);
    reopened.dispatch(UiAction::Invoke { command: CommandId::ColorMixPaint }).unwrap();
    assert!(reopened.tools.overrides.get(&blender).is_none_or(|o| !o.contains_key("color_mixing")));

    let mut older: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let overrides = older["tools"]["overrides"][blender.to_string()].as_object_mut().unwrap();
    assert!(overrides.remove("color_mixing").is_some());
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(serde_json::from_value(older).unwrap()).unwrap();
    reopened.select_brush(blender).unwrap();
    assert_eq!(mixing_space(&reopened), ColorMixSpace::Paint);
}

#[test]
fn stamp_brush_mixing_section_paint_round_trip_and_unknown_future_mix_fallback() {
    use layer_core::ColorMixSpace;
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    s.select_brush(pb).unwrap();
    assert!(!s.state.tool_actions.iter().any(|a| a.group() == Some(ToolActionGroup::ColorMixing)));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Section { section: crate::BrushSettingsSection::Mixing } }).unwrap();
    let mixing_group = s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Mixing).expect("stamp brush exposes Mixing section");
    let row_ids: Vec<_> = mixing_group.rows.iter().map(|r| r.setting.id).collect();
    assert_eq!(row_ids, ["dilution", "charge", "attack", "pull", "charge_depletion", "blur", "wetness_jitter", "over_paint", "average_pickup"]);
    let mixing_choice = mixing_group.choices.iter()
        .find(|c| matches!(&c.option, ToolOption::Choice { id: "color_mixing", segmented: true, items, .. } if items.len() == 4))
        .expect("segmented 4-button color_mixing choice");
    assert_eq!((mixing_choice.enabled, &*mixing_choice.note, &*mixing_choice.description), (false, "", "Works when Color pickup or Dilution is above 0 %"));

    s.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.45 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().choice("color_mixing").unwrap().note.contains("physical light"));
    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.6 }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixPaint }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.mix_space, ColorMixSpace::Paint);
    assert!(s.engine.configured_brush().is_stamp());
    assert!(s.engine.configured_brush().mixes_stamp_paint());
    let paint_note = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .find(|g| g.section == crate::BrushSettingsSection::Mixing).unwrap()
        .choices.iter().find(|c| c.id() == Some("color_mixing")).unwrap().note.clone();
    assert!(paint_note.contains("real pigment"), "{paint_note}");
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixClassic }).unwrap();
    let classic_note = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .find(|g| g.section == crate::BrushSettingsSection::Mixing).unwrap()
        .choices.iter().find(|c| c.id() == Some("color_mixing")).unwrap().note.clone();
    assert!(classic_note.contains("transfer curve"), "{classic_note}");
    s.dispatch(UiAction::ResetToolSetting { id: "color_mixing".into() }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.mix_space, ColorMixSpace::LinearRgb);
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixPaint }).unwrap();

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(serde_json::from_str(&saved).unwrap()).unwrap();
    reopened.select_brush(pb).unwrap();
    assert_eq!(reopened.engine.configured_brush().wet_mix.mix_space, ColorMixSpace::Paint);
    assert!((reopened.engine.configured_brush().wet_mix.dilution - 0.45).abs() < 1e-5);

    let mut future: serde_json::Value = serde_json::from_str(&saved).unwrap();
    future["tools"]["overrides"][pb.to_string()]["color_mixing"] = serde_json::json!(9.0);
    let restored = crate::EditingState::restore(&future.to_string(), &Localizer::shared(UiLanguage::English));
    let mut degraded = session(Platform::Gtk);
    degraded.restore_editing(restored).unwrap();
    degraded.select_brush(pb).unwrap();
    assert_eq!(degraded.engine.configured_brush().wet_mix.mix_space, ColorMixSpace::LinearRgb);
    assert!((degraded.engine.configured_brush().wet_mix.dilution - 0.45).abs() < 1e-5);

    let uid = layer_core::authored::PortableId::random();
    let pack = serde_json::json!({
        "format": "capy.brushes",
        "version": 1,
        "kind": "pack",
        "brushes": [{
            "uid": uid,
            "base": "builtin:Paintbrush",
            "name": "Future Mix",
            "settings": { "dilution": 0.4, "color_mixing": 9.0 }
        }]
    });
    let manifest = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&pack).unwrap()).unwrap();
    assert_eq!(manifest.brushes.len(), 1);
    assert!(!manifest.brushes[0].settings.contains_key("color_mixing"));
    assert_eq!(manifest.brushes[0].settings.get("dilution"), Some(&0.4));
}

#[test]
fn brush_pack_drops_any_unusable_color_mixing_value() {
    for bad in [
        serde_json::json!(-1.0),
        serde_json::json!(1.5),
        serde_json::json!(9.0),
        serde_json::json!("future"),
    ] {
        let uid1 = layer_core::authored::PortableId::random();
        let uid2 = layer_core::authored::PortableId::random();
        let pack = serde_json::json!({
            "format": "capy.brushes",
            "version": 1,
            "kind": "pack",
            "brushes": [
                {
                    "uid": uid1,
                    "base": "builtin:Paintbrush",
                    "name": "Bad Mix",
                    "settings": { "dilution": 0.4, "color_mixing": bad }
                },
                {
                    "uid": uid2,
                    "base": "builtin:Paintbrush",
                    "name": "Good Brush",
                    "settings": { "dilution": 0.3 }
                }
            ]
        });
        let manifest = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&pack).unwrap())
            .unwrap_or_else(|e| panic!("unusable color_mixing {bad:?} must fall back, not reject pack: {e:?}"));
        assert_eq!(manifest.brushes.len(), 2);
        assert!(!manifest.brushes[0].settings.contains_key("color_mixing"), "{bad:?} must be dropped");
        assert_eq!(manifest.brushes[0].settings.get("dilution"), Some(&0.4));
        assert_eq!(manifest.brushes[1].settings.get("dilution"), Some(&0.3));
    }
}

#[test]
fn dither_hides_color_mixing_without_discarding_saved_choice() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let preset = DefaultBrushPreset::DitherBlender as u32;
        let mut editing = s.editing_state();
        editing.tools.overrides.entry(preset).or_default().insert("color_mixing".into(), layer_core::ColorMixSpace::Classic as u8 as f32);
        s.restore_editing(editing).unwrap();
        s.select_brush(preset).unwrap();
        assert!(!s.state.tool_actions.iter().any(|a| a.group() == Some(ToolActionGroup::ColorMixing)));
        assert_eq!(s.engine.configured_brush().wet_mix.mix_space, layer_core::ColorMixSpace::Classic);
        assert!(s.editing_state().tools.overrides[&preset].contains_key("color_mixing"));
    }
}

#[test]
fn taper_section_follows_smoothing_with_its_choice_then_the_current_mode_sliders() {
    let section = |s: &UiSession<Recorder>| -> Option<Vec<&'static str>> {
        let options = s.state.tool_options();
        let at = options.iter().position(|o| matches!(o, ToolOption::Choice { id: "taper", .. }))?;
        let ToolOption::Choice { label, labeled: true, segmented: true, items, heading, .. } = &options[at] else { panic!("an inline labeled bar") };
        assert_eq!((label.as_ref(), items.len()), ("Taper type", 4));
        let field = |o: &ToolOption| match o { ToolOption::Numeric(f) => Some(f.clone()), _ => None };
        assert_eq!(field(&options[at - 1]).unwrap().id, "pressure_smoothing", "the section follows Smoothing");
        assert_eq!(options[at].anchor(), options.get(at + 1).and_then(field).map(|f| f.id), "hosts place the choice by its anchor");
        let sliders: Vec<_> = options[at + 1..].iter().map_while(field)
            .take_while(|f| f.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()).map(|f| f.id).collect();
        assert_eq!(sliders, s.state.tool_settings.iter().filter(|f| f.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()).map(|f| f.id).collect::<Vec<_>>());
        assert_eq!(options.get(at + 1 + sliders.len()).and_then(field).map(|f| f.group_id), Some(MessageId::TOOL_SETTING_GROUP_TIP.key()), "Tip follows the section");
        let titles = heading.iter().map(|h| h.to_string()).chain(options.get(at + 1).and_then(field)
            .filter(|f| f.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()).map(|f| f.group.to_string())).collect::<Vec<_>>();
        assert_eq!(titles, ["Taper"], "one Taper heading, from the choice only when the section has no sliders");
        Some(sliders)
    };
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    assert!(s.command(CommandId::TaperAuto).selected);
    assert!(s.state.tool_actions.iter().all(|a| tool_settings::taper(a.command).is_none()), "the choice is not a mode bar");
    assert_eq!(section(&s).unwrap(), ["corner_sharpness"]);
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    assert_eq!(section(&s).unwrap(), ["taper_start", "taper_end", "taper_pointiness", "corner_sharpness"]);
    s.dispatch(UiAction::SetToolSetting { id: "taper_start_widths".into(), value: 4.5 }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::TaperProportional }).unwrap();
    assert_eq!(section(&s).unwrap(), ["taper_start", "taper_end", "taper_pointiness", "corner_sharpness"]);
    s.dispatch(UiAction::SetToolSetting { id: "taper_end_share".into(), value: 0.45 }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::TaperOff }).unwrap();
    assert_eq!(section(&s).unwrap(), ["corner_sharpness"]);
    assert!(s.dispatch(UiAction::SetToolSetting { id: "taper_start_widths".into(), value: 1. }).is_err());
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    let taper = s.engine.configured_brush().taper;
    assert_eq!((taper.mode, taper.fixed_widths[0], taper.proportional_shares[1]), (layer_core::TaperMode::Fixed, 4.5, 0.45));
    assert!(!s.engine.can_undo(), "brush options are not document edits");

    for preset in [
        DefaultBrushPreset::Pencil,
        DefaultBrushPreset::PastelBlock,
        DefaultBrushPreset::Paintbrush,
        DefaultBrushPreset::FineDaggerAirbrush,
        DefaultBrushPreset::TexturedFlat,
        DefaultBrushPreset::DryScumble,
        DefaultBrushPreset::TransparentGlaze,
    ] {
        s.select_brush(preset as u32).unwrap();
        let sharp = layer_engine::can_sharpen(s.engine.configured_brush());
        assert!(s.command(CommandId::TaperAuto).selected, "{preset:?}");
        assert_eq!(section(&s).unwrap(), if sharp { &["corner_sharpness"][..] } else { &[][..] }, "{preset:?}");
        s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
        assert_eq!(
            section(&s).unwrap(),
            if sharp { &["taper_start", "taper_end", "taper_pointiness", "corner_sharpness"][..] } else { &["taper_start", "taper_end", "taper_pointiness"][..] },
            "{preset:?}",
        );
    }

    s.select_brush(DefaultBrushPreset::MultiplyGlaze as u32).unwrap();
    assert!(!layer_engine::can_taper(s.engine.configured_brush()));
    assert!(section(&s).is_none() && !s.state.tool_settings.iter().any(|f| f.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()));
    for (_, command, _) in crate::tool_settings::TAPERS {
        assert!(!s.command(command).enabled);
        assert_eq!(s.dispatch(UiAction::Invoke { command }).unwrap_err(), "Choose a brush that tapers first");
    }
}

#[test]
fn stored_taper_overrides_restore_in_either_order() {
    use crate::tool_settings::edit_value;
    let pen = DefaultBrushPreset::GPen;
    let values = [("taper_start_widths", 6.), ("taper_end_share", 0.2), ("taper_pointiness", 0.8)];
    let mode = ("taper", layer_core::TaperMode::Proportional as u8 as f32);
    let apply = |order: &[(&str, f32)]| order.iter()
        .try_fold(layer_core::default_brush(pen), |brush, &(id, value)| edit_value(&brush, id, value)).unwrap().taper;
    let expected = apply(&[mode, values[0], values[1], values[2]]);
    assert_eq!(apply(&[values[0], values[1], values[2], mode]), expected);
    assert_eq!(expected, layer_core::BrushTaper {
        mode: layer_core::TaperMode::Proportional, fixed_widths: [6., 5.], proportional_shares: [0.3, 0.2], pointiness: 0.8,
    });
    for (id, value) in [("taper", 4.), ("taper_start_widths", 200.5), ("taper_end_share", 0.6), ("taper_pointiness", -0.1)] {
        assert!(edit_value(&layer_core::default_brush(pen), id, value).is_err(), "{id} {value}");
    }

    let mut s = session(Platform::Gtk);
    let mut editing = s.editing_state();
    editing.tools.overrides.insert(pen as u32, values.into_iter().chain([mode]).map(|(id, value)| (id.into(), value)).collect());
    s.restore_editing(editing).unwrap();
    s.select_brush(pen as u32).unwrap();
    assert_eq!(s.engine.configured_brush().taper, expected);
    assert_eq!(s.state.tool_settings.iter().filter(|c| c.id.starts_with("taper_")).map(|c| (c.id, c.value)).collect::<Vec<_>>(),
        [("taper_start", 0.3), ("taper_end", 0.2), ("taper_pointiness", 0.8)]);
}

#[test]
fn brushes_without_a_tail_default_to_zero_smoothing_and_others_to_ten_percent() {
    use DefaultBrushPreset::*;
    const NO_TAIL: &[DefaultBrushPreset] = &[
        WetBlender, ColorMixer, OilStick, Bright, TexturedSmear, CanvasSmear, StreakySmear,
        GouacheFlat, AcrylicRound, Scrub, Spotter, AllaPrima, HogFlat, Mongoose, PaintingKnife,
        TeaGouacheWash, CoffeeGouacheWash, SoftLayeredGouache, DoubleLoadedAcrylicFlat,
        BristleDab, OilFineRound, OilGlaze, SplitPickup,
        WatercolorWash, Mop, WatercolorDetail, WetWatercolor, FlatWash, WatercolorGlaze,
        DryBrush, Rigger, ClearWater, LiftingBrush, Filbert, Charger, InkWash,
        CharcoalDust, PastelStipple, Leafield,
    ];
    for preset in DefaultBrushPreset::ALL {
        let expected = if NO_TAIL.contains(&preset) { 0.0 } else { 0.1 };
        assert_eq!(crate::tools::defaults(preset).stabilization.strength, expected, "{preset:?}");
        if let Some(stamp) = crate::tools::stamp_defaults(preset) {
            assert_eq!(stamp.stabilization.strength, expected, "{preset:?} stamp");
        }
    }
    let smoothing = |s: &UiSession<Recorder>| s.engine.configured_brush().stabilization.strength;
    for (platform, device) in [(Platform::Gtk, None), (Platform::Android, Some(DeviceClass::Tablet)), (Platform::Android, Some(DeviceClass::Phone))] {
        let mut s = session(platform);
        if let Some(device) = device { s.set_device_class(device); }
        let mut zero_count = 0usize;
        for choice in crate::brush_catalog() {
            s.select_brush(choice.id).unwrap();
            let expected = if NO_TAIL.iter().any(|&p| p as u32 == choice.id) {
                zero_count += 1;
                0.0
            } else {
                0.1
            };
            assert_eq!(smoothing(&s), expected, "{platform:?} {device:?} {}", choice.label);
        }
        assert_eq!(zero_count, NO_TAIL.len());
        assert!(s.editing_state().tools.overrides.is_empty());
    }
    let (pen, spott) = (GPen as u32, Spotter as u32);
    let mut s = session(Platform::Android);
    s.select_brush(pen).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.06 }).unwrap();
    assert_eq!(s.editing_state().tools.overrides[&pen]["smoothing_strength"], 0.06);
    s.select_brush(spott).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.1 }).unwrap();
    assert_eq!(s.editing_state().tools.overrides[&spott]["smoothing_strength"], 0.1);
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let restored = crate::EditingState::restore(&saved, s.localization());
    assert_eq!(restored.tools.overrides[&spott]["smoothing_strength"], 0.1);
    assert_eq!(restored.tools.brush(spott).unwrap().stabilization.strength, 0.1);
    s.reset_brushes().unwrap();
    assert_eq!(smoothing(&s), 0.0, "Reset returns Spott to 0");
    s.select_brush(pen).unwrap();
    assert_eq!(smoothing(&s), 0.1, "Reset returns G-Pen to 10");
}

#[test]
fn auto_taper_starts_on_only_for_tools_that_come_to_a_point() {
    use layer_core::TaperMode;
    let auto = |preset| crate::tools::defaults(preset).taper.mode == TaperMode::Auto;
    let blunt: Vec<_> = DefaultBrushPreset::ALL.into_iter().filter(|&preset| auto(preset)).filter(|&preset| {
        match crate::tools::group(preset as u32) {
            ToolGroup::Marker | ToolGroup::Eraser | ToolGroup::Oil | ToolGroup::Texture => true,
            ToolGroup::Airbrush => preset != DefaultBrushPreset::FineDaggerAirbrush,
            _ => false,
        }
    }).collect();
    assert_eq!(blunt, [], "these ends stay full width");
    for preset in [DefaultBrushPreset::Sumi, DefaultBrushPreset::FlyingWhite, DefaultBrushPreset::WetSumi, DefaultBrushPreset::SplitEdgeSumi, DefaultBrushPreset::GrainySumi, DefaultBrushPreset::SplinterSumi, DefaultBrushPreset::SplayedSumi, DefaultBrushPreset::FadingWash, DefaultBrushPreset::SplitLiner, DefaultBrushPreset::BandedInk, DefaultBrushPreset::Hatching, DefaultBrushPreset::ParallelLines, DefaultBrushPreset::CrumblingCharcoal, DefaultBrushPreset::BlackboardChalk, DefaultBrushPreset::PavementChalk, DefaultBrushPreset::PorousGouache, DefaultBrushPreset::BroadCharcoal, DefaultBrushPreset::DraggedCharcoal, DefaultBrushPreset::DryScript, DefaultBrushPreset::WornHalftone, DefaultBrushPreset::CharcoalVeil, DefaultBrushPreset::CalligraphyPen, DefaultBrushPreset::FountainPen, DefaultBrushPreset::Marker, DefaultBrushPreset::Monoline] {
        assert!(!auto(preset), "{preset:?}");
    }
    for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::Fude, DefaultBrushPreset::Inkpen, DefaultBrushPreset::Pencil, DefaultBrushPreset::Charcoal, DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Rake] {
        assert!(auto(preset), "{preset:?}");
    }
}

#[test]
fn pens_default_to_auto_taper_that_saves_nothing() {
    use layer_core::TaperMode;
    let pen = DefaultBrushPreset::GPen as u32;
    let sized = |platform, device: Option<DeviceClass>, viewport: [u32; 2], overrides: Option<(&str, f32)>| {
        let mut s = session(platform);
        s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(platform)).unwrap();
        if let Some(device) = device { s.set_device_class(device); }
        if let Some((id, value)) = overrides {
            let mut editing = s.editing_state();
            editing.tools.overrides.insert(pen, [(id.into(), value)].into());
            s.restore_editing(editing).unwrap();
        }
        s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
        s.select_brush(pen).unwrap();
        s
    };
    let mode = |s: &UiSession<Recorder>| s.engine.configured_brush().taper.mode;
    let devices = [(Platform::Gtk, None), (Platform::Web, Some(DeviceClass::Desktop)), (Platform::Android, Some(DeviceClass::Tablet)), (Platform::Android, Some(DeviceClass::Phone))];
    for (platform, device) in devices {
        for viewport in [[1280, 800], [412, 891]] {
            let s = sized(platform, device, viewport, None);
            assert_eq!(mode(&s), TaperMode::Auto, "{platform:?} {device:?} {viewport:?}");
            assert!(s.command(CommandId::TaperAuto).selected);
            assert!(!s.state.tool_settings.iter().any(|c| c.id.starts_with("taper_")), "Auto shows no sliders");
        }
    }

    let mut s = sized(Platform::Android, Some(DeviceClass::Phone), [412, 891], None);
    assert!(!s.editing_state().tools.overrides.contains_key(&pen), "the default saves nothing");
    s.dispatch(UiAction::Invoke { command: CommandId::TaperOff }).unwrap();
    assert_eq!(s.editing_state().tools.overrides[&pen]["taper"], TaperMode::Off as u8 as f32);
    s.reset_brushes().unwrap();
    assert_eq!(mode(&s), TaperMode::Auto, "Reset returns to Auto");
    assert!(s.editing_state().tools.overrides.is_empty());
    s.set_device_class(DeviceClass::Tablet);
    assert_eq!(mode(&s), TaperMode::Auto, "the device class leaves the taper alone");

    let s = sized(Platform::Android, Some(DeviceClass::Phone), [412, 891], Some(("taper", TaperMode::Off as u8 as f32)));
    assert_eq!(mode(&s), TaperMode::Off, "a stored choice wins");

    let mut s = sized(Platform::Android, Some(DeviceClass::Phone), [412, 891], None);
    s.select_brush(DefaultBrushPreset::MultiplyGlaze as u32).unwrap();
    assert!(!s.state.tool_settings.iter().any(|f| f.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()));
}

#[test]
fn only_tapering_brushes_take_taper_values_from_settings_or_saved_overrides() {
    use layer_core::TaperMode;
    let brush = DefaultBrushPreset::MultiplyGlaze;
    let mut s = session(Platform::Gtk);
    s.select_brush(brush as u32).unwrap();
    assert!(!layer_engine::can_taper(s.engine.configured_brush()));
    for (id, value) in [("taper", TaperMode::Fixed as u8 as f32), ("taper_end_widths", 4.), ("taper_pointiness", 0.2)] {
        assert!(s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).is_err(), "{id}");
    }
    assert_eq!(s.engine.configured_brush().taper, layer_core::BrushTaper::default());

    let saved = [("taper", TaperMode::Fixed as u8 as f32), ("taper_end_widths", 4.), ("flow", 0.5)];
    let mut editing = s.editing_state();
    editing.tools.overrides.insert(brush as u32, saved.into_iter().map(|(id, value)| (id.into(), value)).collect());
    let pencil = DefaultBrushPreset::Pencil as u32;
    editing.tools.overrides.insert(pencil, [("size".into(), 20.), ("flow".into(), 0.7)].into());
    let paint = DefaultBrushPreset::Paintbrush as u32;
    editing.tools.overrides.insert(paint, [("size".into(), 64.), ("flow".into(), 0.7)].into());
    let text = serde_json::to_string(&editing).unwrap();
    s.restore_editing(editing).unwrap();
    s.select_brush(brush as u32).unwrap();
    let configured = s.engine.configured_brush();
    assert_eq!((configured.taper, configured.flow), (layer_core::BrushTaper::default(), 0.5));
    assert_eq!(s.editing_state().tools.overrides[&(brush as u32)].len(), 3, "reading keeps the values it ignores");
    let restored = crate::EditingState::restore(&text, &crate::Localizer::shared(crate::UiLanguage::English));
    assert_eq!(restored.tools.overrides[&(brush as u32)].len(), 3);

    for (upgraded, size) in [(pencil, 20.), (paint, 64.)] {
        s.select_brush(upgraded).unwrap();
        let configured = s.engine.configured_brush();
        assert_eq!((configured.taper.mode, configured.diameter, configured.flow), (TaperMode::Auto, size, 0.7));
        assert_eq!(s.editing_state().tools.overrides[&upgraded].len(), 2, "upgrade read does not write taper");
    }
}

#[test]
fn taper_rows_keep_their_identity_when_the_taper_type_changes() {
    let taper = MessageId::TOOL_SETTING_GROUP_TAPER.key();
    let rows = |s: &UiSession<Recorder>| -> Vec<_> {
        s.state.tool_settings.iter().filter(|f| f.group_id == taper).map(|f| (f.id, f.label.clone(), f.numeric.clone(), f.value)).collect()
    };
    let identities = |rows: &[(&'static str, std::sync::Arc<str>, crate::NumericControl, f32)]| -> Vec<_> { rows.iter().map(|row| (row.0, row.1.clone())).collect() };
    let anchor = |s: &UiSession<Recorder>| s.state.tool_options().iter().find_map(|o| match o { ToolOption::Choice { id: "taper", before, .. } => Some(*before), _ => None });
    let pen = DefaultBrushPreset::GPen as u32;
    let mut s = session(Platform::Gtk);
    s.select_brush(pen).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "taper_start".into(), value: 4.5 }).unwrap();
    let (fixed, fixed_anchor) = (rows(&s), anchor(&s));
    s.dispatch(UiAction::Invoke { command: CommandId::TaperProportional }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "taper_end".into(), value: 0.45 }).unwrap();
    let proportional = rows(&s);
    assert_eq!(identities(&fixed), identities(&proportional), "Fixed and Proportional show the same rows");
    assert_eq!(anchor(&s), fixed_anchor, "the Taper type choice keeps its place");
    assert_ne!(fixed[0].2, proportional[0].2, "the unit and range follow the type");
    assert_eq!((fixed[0].3, proportional[1].3), (4.5, 0.45));
    let overrides = &s.tools.overrides[&pen];
    assert_eq!((overrides.get("taper_start_widths"), overrides.get("taper_end_share")), (Some(&4.5), Some(&0.45)), "values keep their saved IDs");
    s.dispatch(UiAction::ResetToolSetting { id: "taper_end".into() }).unwrap();
    assert_eq!(s.engine.configured_brush().taper.proportional_shares[1], layer_core::BrushTaper::default().proportional_shares[1]);
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    assert_eq!(identities(&rows(&s)), identities(&fixed));
    assert_eq!(rows(&s)[0].3, 4.5);
    s.dispatch(UiAction::Invoke { command: CommandId::TaperOff }).unwrap();
    assert_eq!(rows(&s).iter().map(|r| r.0).collect::<Vec<_>>(), ["corner_sharpness"], "Off hides taper rows and keeps Corner sharpness");
}

#[test]
fn fixed_taper_sliders_put_four_widths_at_the_middle_of_a_log_track_to_fifty() {
    use crate::{NumericMapping, NumericOperation};
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let numeric = |s: &UiSession<Recorder>, id: &str| s.state.tool_settings.iter().find(|c| c.id == id).unwrap().numeric.clone();
    let at = |control: &crate::NumericControl, position: f64| control.resolve(0., NumericOperation::Position { position }).unwrap().value;
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    for id in ["taper_start", "taper_end"] {
        let widths = numeric(&s, id);
        assert_eq!((widths.mapping, widths.soft_max, widths.max), (NumericMapping::LogMiddle { middle: 4. }, 50., 200.), "{id}");
        assert_eq!([0., 0.5, 1.].map(|position| at(&widths, position)), [0., 4., 50.], "{id}");
        assert!(at(&widths, 0.25) < 1.5 && at(&widths, 0.75) > 12., "{id} gives short tapers most of the track");
        assert_eq!(widths.resolve(0., NumericOperation::Expression { text: "120".into() }).unwrap().value, 120.);
    }
    s.dispatch(UiAction::SetToolSetting { id: "taper_start".into(), value: 120. }).unwrap();
    assert_eq!(s.engine.configured_brush().taper.fixed_widths[0], 120.);
    s.dispatch(UiAction::Invoke { command: CommandId::TaperProportional }).unwrap();
    for id in ["taper_start", "taper_end"] {
        let share = numeric(&s, id);
        assert_eq!(share.mapping, NumericMapping::Linear, "{id}");
        assert!((at(&share, 0.5) - 0.25).abs() <= 0.001, "{id} stays linear");
    }
}

#[test]
fn watercolor_toolbar_bindings_edit_live_settings_and_preserve_saved_legacy_overrides() {
    use layer_core::ColorMixSpace;
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    let bound = |s: &mut UiSession<Recorder>, action: UiAction| {
        let wrapped = s.test_wrap_control(ControlSurface::Toolbar, action).ok_or_else(|| "unbound".to_string())?;
        s.dispatch(wrapped)
    };
    let live = ["watercolor_strength", "water_load", "pull", "watercolor_character_scale", "watercolor_edge_softness", "watercolor_capacity"];
    for hidden in ["wet_edge", "edge_width", "wet_flow", "dry_flow", "distance", "flow", "dilution", "paint", "hardness", "watercolor_character"] {
        assert!(!s.state.tool_settings.iter().any(|setting| setting.id == hidden), "{hidden}");
    }
    for id in live {
        assert!(s.state.tool_settings.iter().any(|setting| setting.id == id), "{id}");
    }
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixClassic }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.mix_space, ColorMixSpace::Classic);
    assert!(!s.state.tool_actions.iter().any(|action| action.group() == Some(ToolActionGroup::ColorMixing)));

    let legacy = [("flow", 0.3), ("paint", 0.2), ("dilution", 0.3), ("opacity", 0.7), ("hardness", 0.6), ("spacing", 0.05),
        ("size_jitter", 0.1), ("rotation_jitter", 0.2), ("edge_width", 6.0), ("wet_edge", 0.5),
        ("wet_flow", 0.5), ("dry_flow", 0.4), ("distance", 10.0)];
    let mut saved_value = serde_json::to_value(s.editing_state()).unwrap();
    for (id, value) in legacy {
        saved_value["tools"]["overrides"][(DefaultBrushPreset::WatercolorWash as u32).to_string()][id] = serde_json::json!(value);
    }
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(EditingState::restore(&saved_value.to_string(), &Localizer::shared(UiLanguage::English))).unwrap();
    reopened.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    let kept = &reopened.editing_state().tools.overrides[&(DefaultBrushPreset::WatercolorWash as u32)];
    assert_eq!(["wet_flow", "dry_flow", "distance"].map(|id| kept[id]), [0.5, 0.4, 10.0]);
    let brush = reopened.engine.configured_brush();
    assert_eq!((brush.flow, brush.wet_mix.amount_of_paint, brush.wet_mix.dilution, brush.opacity, brush.hardness, brush.spacing),
        (0.3, 0.2, 0.3, 0.7, 0.6, 0.05));
    assert_eq!((brush.shape.size_jitter, brush.shape.rotation_jitter, brush.rendering.edge_width, brush.rendering.wet_edge, brush.wet_mix.mix_space),
        (0.1, 0.2, 6.0, 0.5, ColorMixSpace::Classic));
    let shown = |s: &UiSession<Recorder>, id: &str| s.state.tool_settings.iter().find(|setting| setting.id == id).unwrap().value;
    assert!((shown(&reopened, "watercolor_strength") - layer_core::watercolor_strength(0.2)).abs() < 1e-6);
    assert!((shown(&reopened, "watercolor_edge_softness") - 0.4).abs() < 1e-6);
    let value = crate::tool_settings::value;
    let defaults = crate::tools::defaults(DefaultBrushPreset::WatercolorWash);
    for id in live {
        let step = if id == "water_load" { -1. } else { 1. };
        bound(&mut reopened, UiAction::StepToolSetting { id: id.into(), steps: step }).unwrap();
        assert_ne!(value(reopened.engine.configured_brush(), id), value(&defaults, id), "{id}");
        bound(&mut reopened, UiAction::ResetToolSetting { id: id.into() }).unwrap();
        assert_eq!(value(reopened.engine.configured_brush(), id), value(&defaults, id), "{id}");
    }
    let brush = reopened.engine.configured_brush();
    assert_eq!((brush.wet_mix.amount_of_paint, brush.hardness), (defaults.wet_mix.amount_of_paint, defaults.hardness), "reset replaces the legacy keys it supersedes");
    assert_eq!((brush.flow, brush.wet_mix.dilution, brush.opacity, brush.spacing), (0.3, 0.3, 0.7, 0.05), "hidden legacy keys stay applied");
    assert_eq!(crate::ToolbarNumericBinding::BrushStrength.field(&reopened.state).unwrap().id, "watercolor_strength");
    reopened.dispatch(UiAction::SetBrushStrength { value: 0.75 }).unwrap();
    assert!((reopened.engine.configured_brush().wet_mix.amount_of_paint - 0.649_519).abs() < 1e-5, "the toolbar and ring Strength set paint load");
}

#[test]
fn non_brush_tools_do_not_edit_hidden_watercolor_opacity() {
    let preset = DefaultBrushPreset::WatercolorWash as u32;
    let mut s = session(Platform::Gtk);
    let legacy = 0.7;
    s.try_mutate_session(|m| m.tools.set_override(preset, "opacity", legacy, m.localization)).unwrap();
    s.select_brush(preset).unwrap();
    let before = s.engine.configured_brush().clone();
    for command in [CommandId::Fill, CommandId::Gradient, CommandId::Figure, CommandId::LassoFill] {
        s.dispatch(UiAction::Invoke { command }).unwrap();
        let offered = s.state.tool_settings.iter().any(|setting| setting.id == "opacity");
        let edited = s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.2 });
        assert!(!offered && edited.is_err(), "{command:?} only accepts offered controls");
        assert_eq!(s.dispatch(UiAction::SetBrushOpacity { value: 0.3 }).is_ok(), offered);
        s.select_brush(preset).unwrap();
        assert_eq!(s.engine.configured_brush().opacity, before.opacity, "{command:?} changed Watercolor's hidden opacity");
        assert_eq!(s.engine.configured_brush().wet_mix.amount_of_paint, before.wet_mix.amount_of_paint);
    }
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    restored.select_brush(preset).unwrap();
    assert_eq!(restored.engine.configured_brush().opacity, legacy, "released opacity still survives reading and writing");
}

#[test]
fn watercolor_strength_returns_to_its_preset_without_a_change() {
    let en = Localizer::shared(UiLanguage::English);
    let mut tools = crate::tools::ToolMemory::default();
    for (preset, authored) in [(DefaultBrushPreset::WatercolorWash, 0.5), (DefaultBrushPreset::Mop, 0.45)] {
        let id = preset as u32;
        let initial = tools.brush(id).unwrap();
        let projected = crate::tool_settings::value(&initial, "watercolor_strength").unwrap();
        for returned in [authored, projected] {
            tools.set_override(id, "watercolor_strength", 0.8, &en).unwrap();
            assert!(tools.values(id).overrides.settings.contains_key("watercolor_strength"));
            assert!(!tools.has_changes(id), "Strength is a working setting");
            tools.set_override(id, "watercolor_strength", returned, &en).unwrap();
            assert!(!tools.values(id).overrides.settings.contains_key("watercolor_strength"), "{preset:?} returning to Strength {returned} leaves no override");
            assert_eq!(tools.brush(id).unwrap().wet_mix.amount_of_paint, initial.wet_mix.amount_of_paint);
        }
    }
}

#[test]
fn converted_liquify_copies_keep_deformation_strength_separate_from_watercolor_paint() {
    let en = Localizer::shared(UiLanguage::English);
    let mut tools = crate::tools::ToolMemory::default();
    let original = DefaultBrushPreset::LiquifyPush as u32;
    tools.set_override(original, "strength", 0.2, &en).unwrap();
    let liquify = tools.duplicate(original, &en).unwrap();
    assert_eq!(tools.brush(liquify).unwrap().deform.strength, 0.2);
    tools.set_brush_type(liquify, crate::BrushType::Watercolor).unwrap();
    let load = tools.brush(liquify).unwrap().wet_mix.amount_of_paint;
    let wash = tools.duplicate(liquify, &en).unwrap();
    let saved = serde_json::to_string(&tools).unwrap();
    let mut tools: crate::tools::ToolMemory = serde_json::from_str(&saved).unwrap();
    tools.drop_unreadable();
    assert_eq!(tools.brush(wash).unwrap().wet_mix.amount_of_paint, load);

    tools.set_override(wash, "watercolor_strength", 0.75, &en).unwrap();
    let wash = tools.duplicate(wash, &en).unwrap();
    tools.set_override(wash, "paint", 0.25, &en).unwrap();
    let copy = tools.duplicate(wash, &en).unwrap();
    tools.update_default(wash, &crate::Localizer::shared(crate::UiLanguage::English)).unwrap();
    for id in [wash, copy] { assert_eq!(tools.brush(id).unwrap().wet_mix.amount_of_paint, 0.25); }

    let clear = DefaultBrushPreset::ClearWater as u32;
    tools.set_override(clear, "dilution", 0.5, &en).unwrap();
    tools.set_override(clear, "watercolor_strength", 0.8, &en).unwrap();
    assert_eq!(tools.brush(clear).unwrap().wet_mix.amount_of_paint, layer_core::watercolor_paint_amount(0.8));
}

#[test]
fn copying_a_custom_wash_keeps_its_edited_character() {
    let en = Localizer::shared(UiLanguage::English);
    let mut tools = crate::tools::ToolMemory::default();
    let mop = DefaultBrushPreset::Mop as u32;
    tools.set_override(mop, "watercolor_character", 0.3, &en).unwrap();
    let own = tools.duplicate(mop, &en).unwrap();
    for value in [0., 1.] {
        tools.set_override(own, "watercolor_character_scale", value, &en).unwrap();
        let before = tools.brush(own).unwrap().contact.unwrap();
        let copy = tools.duplicate(own, &en).unwrap();
        tools.update_default(own, &crate::Localizer::shared(crate::UiLanguage::English)).unwrap();
        for id in [own, copy] { assert_eq!(tools.brush(id).unwrap().contact.unwrap(), before); }
        if value > 0. { assert!(before.ridge > 0. && before.hair_drag > 0.); }
    }
}

fn watercolor_session(quiet: bool) -> (UiSession<Recorder>, SourceTarget, impl FnMut(&mut UiSession<Recorder>)) {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    let target = s.engine.document().working.target.unwrap();
    let mut now = 0;
    let mut frame = move |s: &mut UiSession<Recorder>| { now += 16_000_000; s.frame(now, now).unwrap(); };
    for (sequence, phase, point) in [(1, PenPhase::Down, [100., 100.]), (2, PenPhase::Move, [200., 200.]), (3, PenPhase::Up, [200., 200.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..30 { frame(&mut s); }
    if quiet { s.renderer_mut().wet.quiet.push((target, 1)); }
    for _ in 0..3 { frame(&mut s); }
    assert!(s.engine.is_wet() != quiet && !s.engine.wet_refresh_pending(), "quiet ends the wash");
    (s, target, frame)
}

#[test]
fn parking_a_flowing_wash_waits_for_its_own_capture_once() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
    let stroke = root(&s);
    s.state.requests.clear();
    let _switch = s.hold_document_switch().unwrap();
    assert!(!s.can_park_document(), "the stroke's own capture is not fresh for parking");
    for _ in 0..10 { if s.can_park_document() { break; } frame(&mut s); }
    assert!(s.can_park_document() && root(&s) != stroke && !s.engine.is_wet(), "parking captures the wash itself and ends it");
    let parked = root(&s);
    let _again = s.hold_document_switch().unwrap();
    assert!(s.can_park_document() && root(&s) == parked, "holding the switch again keeps the fresh capture");
    s.park_document().unwrap();
}

#[test]
fn a_wash_that_dries_while_a_question_waits_is_no_new_step() {
    let (mut s, _, mut frame) = watercolor_session(false);
    let asked = s.editor_stamp();
    let _switch = s.hold_document_switch().unwrap();
    for _ in 0..10 { if s.can_park_document() { break; } frame(&mut s); }
    assert!(!s.engine.is_wet() && s.editor_stamp() != asked && s.editor_stamp().same_steps(&asked));
    invoke(&mut s, CommandId::AddLayer);
    assert!(!s.editor_stamp().same_steps(&asked));
}

#[test]
fn parking_reports_its_failed_capture_after_the_wash_has_ended() {
    let (mut s, target, _) = watercolor_session(false);
    s.renderer_mut().capture_failure = Some("refused");
    let _switch = s.hold_document_switch().unwrap();
    let mut now = 1_000_000_000;
    let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; let _ = s.frame(now, now); };
    for _ in 0..3 { frame(&mut s); }
    let data = s.engine.document().target_raster(target).unwrap().try_data().expect("the parking capture was submitted").unwrap();
    for tile in data.tiles.values().filter(|tile| tile.try_backing().is_none()) { tile.publish(Err("refused".into())).unwrap(); }
    for _ in 0..3 { frame(&mut s); }
    assert!(!s.engine.is_wet() && !s.engine.wet_refresh_pending(), "the failed capture ended the wash");
    assert_eq!(notice_text(&s), Some("refused"), "the held switch reports the parking capture's failure");
}

#[test]
fn a_pixel_reading_command_waits_for_a_fresh_capture_and_runs_once() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
    let quiet = root(&s);
    let layers = |s: &UiSession<Recorder>| s.engine.document().artwork.paint.iter().count();
    let count = layers(&s);
    let id = crate::occurrence_token(s.engine.document().working.occurrence.unwrap());
    s.dispatch(UiAction::Layer { action: LayerAction::Duplicate { id } }).unwrap();
    assert_eq!(layers(&s), count, "Duplicate waits for the wash capture");
    for _ in 0..10 { frame(&mut s); }
    assert_eq!(layers(&s), count + 1, "Duplicate runs once after its capture");
    assert!(root(&s) != quiet && s.engine.is_wet(), "a reader keeps the wash flowing");
    let source = s.engine.document().target_raster(target).unwrap().clone();
    assert!(s.engine.document().artwork.paint.iter().filter(|(_, _, paint)| paint.raster == source).count() == 2, "the copy holds the fresh capture");
}

#[test]
fn an_image_derived_selection_on_a_wet_layer_reads_it_without_a_capture() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let stroke = s.engine.document().target_raster(target).unwrap().identity();
    invoke(&mut s, CommandId::ColorSelect);
    let requests = s.renderer_mut().region_requests.len();
    pen_at(&mut s, 10, PenPhase::Down, [150., 150.]);
    pen_at(&mut s, 11, PenPhase::Up, [150., 150.]);
    for _ in 0..10 { if s.renderer_mut().region_requests.len() > requests { break; } frame(&mut s); }
    let request = s.renderer_mut().region_requests.last().unwrap().clone();
    assert!(!s.engine.wet_refresh_pending() && s.engine.document().target_raster(target).unwrap().identity() == stroke, "a selection reads the wet pages without refreshing the layer");
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
        tonal_sample: None, placement: layer_core::Affine::IDENTITY, request_id: request.request_id,
        pixels: std::sync::Arc::new(layer_core::SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444]).unwrap()) });
    frame(&mut s);
    assert!(s.engine.document().working.selection.is_some());
}

#[test]
fn a_fill_tap_on_a_wet_drawing_builds_its_request_from_the_captured_view() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
    let stroke = root(&s);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Visible } }).unwrap();
    let requests = s.renderer_mut().region_requests.len();
    pen_at(&mut s, 10, PenPhase::Down, [150., 150.]);
    pen_at(&mut s, 11, PenPhase::Up, [150., 150.]);
    assert_eq!(s.renderer_mut().region_requests.len(), requests, "the fill tap waits for the wash capture");
    for _ in 0..10 { if s.renderer_mut().region_requests.len() > requests { break; } frame(&mut s); }
    let request = s.renderer_mut().region_requests.last().unwrap().clone();
    let snapshot = request.source.sources().iter().find_map(|source| match source { layer_render::RegionSource::Scene { snapshot, .. } => Some(snapshot.clone()), _ => None }).expect("a scene source");
    let SourceTarget::Paint(paint) = target else { panic!("paint target") };
    assert!(root(&s) != stroke && snapshot.artwork.paint.get(paint).unwrap().raster.identity() == root(&s), "the request reads the captured wash");
    let handed = root(&s);
    assert_eq!(s.renderer_mut().ended, [(target, handed)], "the fill's destination is handed over before the fill reads it");
    assert_eq!(snapshot.revision, s.engine.document().revision, "the request and its destination share one view");
}

#[test]
fn a_transform_on_a_flowing_layer_ends_its_wash_before_it_reads_bounds() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
    let stroke = root(&s);
    let requests = s.renderer_mut().bounds_requests.len();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    assert_eq!(s.renderer_mut().bounds_requests.len(), requests, "the bounds wait for the handoff");
    for _ in 0..10 { if s.renderer_mut().bounds_requests.len() > requests { break; } frame(&mut s); }
    assert!(s.renderer_mut().bounds_requests.len() > requests && root(&s) != stroke && !s.engine.is_wet(), "the transform reads bounds after the wash ended");
    let handed = root(&s);
    assert_eq!(s.renderer_mut().ended, [(target, handed)]);
}

#[test]
fn a_transform_of_a_dry_layer_beside_a_flowing_wash_starts_without_a_handoff() {
    let (mut s, wet, mut frame) = watercolor_session(false);
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    for (sequence, phase, point) in [(4, PenPhase::Down, [300., 300.]), (5, PenPhase::Move, [350., 350.]), (6, PenPhase::Up, [350., 350.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..3 { frame(&mut s); }
    let flowing = |s: &UiSession<Recorder>| s.engine.wet_washes().iter().any(|(target, _)| *target == wet);
    assert!(flowing(&s), "the first layer still flows");
    s.renderer_mut().ended.clear();
    let bounds = layer_core::Rect { min: Point { x: 290., y: 290. }, max: Point { x: 360., y: 360. } };
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    for _ in 0..3 { frame(&mut s); }
    s.renderer_mut().bounds_reply = Some(Ok(bounds));
    for _ in 0..3 { frame(&mut s); }
    assert!(s.operation.transforming() && s.renderer_mut().ended.is_empty() && flowing(&s), "Scale/Rotate starts on the dry layer and leaves the other wash flowing");
    s.cancel_transform().unwrap();
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::Move);
    pen_at(&mut s, 7, PenPhase::Down, [320., 320.]);
    for _ in 0..3 { frame(&mut s); }
    s.renderer_mut().bounds_reply = Some(Ok(bounds));
    pen_at(&mut s, 8, PenPhase::Move, [330., 330.]);
    for _ in 0..3 { frame(&mut s); }
    assert!(s.operation.moving_pixels() && s.renderer_mut().ended.is_empty() && flowing(&s), "a pixel Move starts on the dry layer and leaves the other wash flowing");
}

#[test]
fn a_refused_wash_leaves_a_transform_of_another_layer_running() {
    let (mut s, wet, mut frame) = watercolor_session(false);
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    for (sequence, phase, point) in [(4, PenPhase::Down, [300., 300.]), (5, PenPhase::Move, [350., 350.]), (6, PenPhase::Up, [350., 350.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..3 { frame(&mut s); }
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    for _ in 0..3 { frame(&mut s); }
    s.renderer_mut().bounds_reply = Some(Ok(layer_core::Rect { min: Point { x: 290., y: 290. }, max: Point { x: 360., y: 360. } }));
    for _ in 0..3 { frame(&mut s); }
    assert!(s.operation.transforming(), "the dry layer transforms");
    s.renderer_mut().wet.unowned.push(wet);
    for _ in 0..2 { frame(&mut s); }
    assert!(s.operation.transforming(), "a refusal on the wet layer leaves the other layer's transform running");
}

#[test]
fn a_writer_command_ends_only_the_washes_of_the_layers_it_writes() {
    let (mut s, first, mut frame) = watercolor_session(false);
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    let second = s.engine.document().working.target.unwrap();
    for (sequence, phase, point) in [(4, PenPhase::Down, [300., 300.]), (5, PenPhase::Move, [350., 350.]), (6, PenPhase::Up, [350., 350.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..30 { frame(&mut s); }
    let washes = |s: &UiSession<Recorder>| s.engine.wet_washes().into_iter().map(|(target, _)| target).collect::<Vec<_>>();
    assert!(washes(&s).contains(&first) && washes(&s).contains(&second) && !s.engine.wet_refresh_pending(), "both layers are wet");
    s.renderer_mut().ended.clear();
    invoke(&mut s, CommandId::ClearLayer);
    for _ in 0..10 { frame(&mut s); }
    let ended: Vec<_> = s.renderer_mut().ended.iter().map(|(target, _)| *target).collect();
    assert_eq!(ended, [second], "Clear Layer hands over only the layer it clears");
    assert!(washes(&s) == [first], "the other layer's wash keeps flowing");
}

#[test]
fn an_undo_deferred_behind_a_save_ends_its_wash_when_it_runs() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let checkpoint = s.engine.checkpoint();
    s.state.requests.clear();
    invoke(&mut s, CommandId::SaveDocument);
    invoke(&mut s, CommandId::Undo);
    for _ in 0..10 { if !s.state.requests.is_empty() { break; } frame(&mut s); }
    let id = s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).expect("the save reaches the host").id;
    s.capture_project_save(id).unwrap();
    let notice = s.last_notice_id();
    for _ in 0..10 { if s.engine.checkpoint() != checkpoint { break; } frame(&mut s); }
    assert!(s.engine.checkpoint() != checkpoint && s.last_notice_id() == notice, "the deferred Undo runs once the save is frozen");
    assert!(s.renderer_mut().ended.iter().any(|(ended, _)| *ended == target) && !s.engine.is_wet());
    assert!(s.complete_document_request(id, Ok(true)).is_err());
    let location = DocumentLocation { uri: "file:///undo.capy".into(), name: "undo.capy".into() };
    let fp = crate::DestinationFingerprint::read(&b"undo"[..]).unwrap();
    s.complete_save(id, Some(crate::Place::Outside(location)), crate::FileOutcome::Verified(fp), None).unwrap();
}

#[test]
fn a_save_waiting_on_a_wash_when_the_canvas_stops_says_so_in_the_painters_language() {
    let (mut s, _, _) = watercolor_session(false);
    s.set_localization(crate::Localizer::shared(crate::UiLanguage::Japanese));
    s.state.requests.clear();
    invoke(&mut s, CommandId::SaveDocument);
    assert!(s.file_boundary_pending(), "the Save waits for the wash capture");
    s.suspend_renderer().unwrap();
    let stopped = |s: &UiSession<Recorder>| Some(s.localization().text(crate::MessageId::COMMON_CANVAS_STOPPED).to_string());
    assert!(!s.file_boundary_pending() && !s.state.document_file.busy && s.state.requests.is_empty(), "the stopped Save ends without reaching the host");
    assert_eq!(s.state.host_error, stopped(&s));
    s.set_localization(crate::Localizer::shared(crate::UiLanguage::German));
    assert_eq!(s.state.host_error, stopped(&s), "the error follows the painter's language");
    invoke(&mut s, CommandId::SaveDocument);
    assert!(s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })), "the next Save starts");
}

#[test]
fn a_save_whose_capture_a_stopped_worker_failed_first_says_so_in_the_painters_language() {
    let (mut s, target, _) = watercolor_session(false);
    s.set_localization(crate::Localizer::shared(crate::UiLanguage::Japanese));
    s.state.requests.clear();
    s.renderer_mut().capture_failure = Some("held");
    let mut now = 1_000_000_000;
    let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; let _ = s.frame(now, now); };
    invoke(&mut s, CommandId::SaveDocument);
    for _ in 0..3 { frame(&mut s); }
    let data = s.engine.document().target_raster(target).unwrap().try_data().expect("the Save's capture was submitted").unwrap();
    for tile in data.tiles.values().filter(|tile| tile.try_backing().is_none()) { tile.fail(layer_core::raster::RasterFailure::Stopped("GPU worker stopped before raster capture".into())).unwrap(); }
    frame(&mut s);
    let stopped = Some(s.localization().text(crate::MessageId::COMMON_CANVAS_STOPPED).to_string());
    assert_eq!(s.state.host_error, stopped, "a capture its stopped worker failed says the canvas stopped");
    s.suspend_renderer().unwrap();
    assert!(!s.file_boundary_pending() && !s.state.document_file.busy && s.state.requests.is_empty(), "the stopped Save ends without reaching the host");
    assert_eq!(s.state.host_error, stopped);
}

#[test]
fn a_backstop_refusal_tells_the_painter_to_try_again() {
    let (mut s, target, mut frame) = watercolor_session(false);
    s.renderer_mut().wet.unowned.push(target);
    frame(&mut s);
    frame(&mut s);
    assert_eq!(notice_text(&s), Some(&*s.localization().text(crate::MessageId::DOCUMENTS_ERROR_STALE_CANDIDATE)), "the refused edit asks to be prepared again");
    assert!(!s.engine.is_wet());
}

#[test]
fn quitting_with_a_wet_wash_waits_for_its_closing_capture() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let stroke = s.engine.document().target_raster(target).unwrap().identity();
    s.state.requests.clear();
    s.request_session_close().unwrap();
    assert!(s.capture_waiting() && s.capture_session().is_err(), "the session snapshot waits for the closing capture");
    for _ in 0..10 { if !s.capture_waiting() { break; } frame(&mut s); }
    let capture = s.capture_session().expect("the closing capture is complete");
    let SourceTarget::Paint(paint) = target else { panic!("paint target") };
    let saved = capture.artwork().artwork.paint.get(paint).unwrap().raster.identity();
    assert!(saved != stroke && saved == s.engine.document().target_raster(target).unwrap().identity(), "the session snapshot holds the closing capture");
    s.reset_document_close();
    assert!(!s.capture_waiting() && s.capture_session().is_ok());
}

#[test]
fn a_colour_change_on_a_wet_drawing_ends_the_wash_before_it_prepares_its_candidate() {
    use crate::{ColorWorkflow, ColorPreparation};
    let (mut s, target, mut frame) = watercolor_session(false);
    let stroke = s.engine.document().target_raster(target).unwrap().identity();
    s.state.requests.clear();
    invoke(&mut s, CommandId::AssignProfile);
    for _ in 0..10 { if !s.state.requests.is_empty() { break; } frame(&mut s); }
    let id = s.state.requests.first().expect("the colour request follows its handoff").id;
    assert!(!s.engine.is_wet() && s.engine.document().target_raster(target).unwrap().identity() != stroke, "the colour command ended the wash at a capture");
    let mut workflow = ColorWorkflow::begin(&s, id).unwrap();
    let ColorPreparation::Edit(change) = workflow.select(Some(layer_color::DocumentColorChange::Assign(layer_core::color::RgbSpace::DisplayP3)), false).unwrap() else { panic!("an edit") };
    workflow.candidate = Some(layer_color::prepare_document_color(&workflow.original, change, 1024 * 1024, || false).unwrap().document);
    workflow.comparison_completed().unwrap();
    assert!(workflow.prepare_commit(&s, false, true).is_ok(), "the candidate prepared after the handoff is current");
}

#[test]
fn a_colour_candidate_prepared_before_its_handoff_is_prepared_again() {
    use crate::{ColorWorkflow, ColorPreparation};
    let (mut s, target, mut frame) = watercolor_session(false);
    s.state.requests.clear();
    s.request_document(DocumentRequest::ChangeColor { operation: crate::DocumentColorOperation::Assign }).unwrap();
    let id = s.state.requests.first().unwrap().id;
    let mut workflow = ColorWorkflow::begin(&s, id).unwrap();
    let ColorPreparation::Edit(change) = workflow.select(Some(layer_color::DocumentColorChange::Assign(layer_core::color::RgbSpace::DisplayP3)), false).unwrap() else { panic!("an edit") };
    workflow.candidate = Some(layer_color::prepare_document_color(&workflow.original, change, 1024 * 1024, || false).unwrap().document);
    workflow.comparison_completed().unwrap();
    let stale = Some(s.localization().text(crate::MessageId::DOCUMENTS_ERROR_STALE_CANDIDATE).to_string());
    assert_eq!(workflow.prepare_commit(&s, false, true).err(), stale, "a candidate from a flowing wash is not adopted");
    s.engine.request_ending_capture(Some(&[target]), &[]).unwrap();
    for _ in 0..3 { frame(&mut s); }
    assert!(!s.engine.is_wet());
    assert_eq!(workflow.prepare_commit(&s, false, true).err(), stale, "the handoff made the earlier candidate stale");
}

#[test]
fn a_held_switch_reports_and_renews_a_failed_parking_capture() {
    let (mut s, target, mut frame) = watercolor_session(false);
    s.state.requests.clear();
    let switch = s.hold_document_switch().unwrap();
    s.engine.document().target_raster(target).unwrap().publish(Err("refused".into())).unwrap();
    let notice = s.last_notice_id();
    frame(&mut s);
    assert!(!s.can_park_document() && s.last_notice_id() != notice, "the switch reports the failed capture");
    for _ in 0..10 { if s.can_park_document() { break; } frame(&mut s); }
    assert!(s.can_park_document(), "the held switch renews the capture without the host asking again");
    drop(switch);
}

#[test]
fn a_contact_after_the_closing_capture_leaves_the_quit_snapshot_alone() {
    let (mut s, target, mut frame) = watercolor_session(false);
    s.state.requests.clear();
    s.request_session_close().unwrap();
    for _ in 0..10 { if !s.capture_waiting() { break; } frame(&mut s); }
    let (checkpoint, closing) = (s.engine.checkpoint(), s.engine.document().target_raster(target).unwrap().identity());
    for (sequence, phase, point) in [(20, PenPhase::Down, [100., 300.]), (21, PenPhase::Move, [300., 300.]), (22, PenPhase::Up, [300., 300.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..10 { frame(&mut s); }
    let capture = s.capture_session().unwrap();
    let SourceTarget::Paint(paint) = target else { panic!("paint target") };
    assert_eq!((s.engine.checkpoint(), capture.artwork().artwork.paint.get(paint).unwrap().raster.identity()), (checkpoint, closing), "input after the closing boundary does not reach the drawing");
}

#[test]
fn quitting_a_wet_session_needs_no_parking_capture() {
    let (mut s, _, _) = watercolor_session(false);
    s.state.requests.clear();
    assert!(!s.can_park_document() && s.can_close_session(), "quitting requests its own closing capture");
}

#[test]
fn a_tool_change_during_a_held_fill_tap_cancels_the_tap() {
    let (mut s, _, mut frame) = watercolor_session(false);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Visible } }).unwrap();
    let requests = s.renderer_mut().region_requests.len();
    pen_at(&mut s, 10, PenPhase::Down, [150., 150.]);
    layer(&mut s, LayerAction::Tool { tool: LayerCanvasTool::Paint });
    pen_at(&mut s, 11, PenPhase::Up, [150., 150.]);
    for _ in 0..10 { frame(&mut s); }
    assert_eq!(s.renderer_mut().region_requests.len(), requests, "the tap chosen for Fill does not fill after the tool changed");
}

#[test]
fn a_fill_that_reads_its_own_layer_refreshes_only_that_layer() {
    let (mut s, target, mut frame) = watercolor_session(false);
    let first = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    frame(&mut s);
    let other = s.engine.document().working.target.unwrap();
    for (sequence, phase, point) in [(30, PenPhase::Down, [100., 300.]), (31, PenPhase::Move, [300., 300.]), (32, PenPhase::Up, [300., 300.])] {
        pen_at(&mut s, sequence, phase, point);
        frame(&mut s);
    }
    for _ in 0..30 { frame(&mut s); }
    layer(&mut s, LayerAction::Select { id: crate::occurrence_token(first), mask: false });
    frame(&mut s);
    let root = |s: &UiSession<Recorder>, target| s.engine.document().target_raster(target).unwrap().identity();
    let (own, untouched) = (root(&s, target), root(&s, other));
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Editing } }).unwrap();
    let requests = s.renderer_mut().region_requests.len();
    pen_at(&mut s, 40, PenPhase::Down, [150., 150.]);
    pen_at(&mut s, 41, PenPhase::Up, [150., 150.]);
    for _ in 0..10 { if s.renderer_mut().region_requests.len() > requests { break; } frame(&mut s); }
    assert!(s.renderer_mut().region_requests.len() > requests && root(&s, target) != own, "the fill refreshes the layer it reads");
    assert_eq!(root(&s, other), untouched, "the fill leaves the other wet layer flowing");
}

#[test]
fn a_transform_waiting_for_its_capture_does_not_open_on_another_layer() {
    let (mut s, _, mut frame) = watercolor_session(false);
    s.state.requests.clear();
    let wet = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    frame(&mut s);
    let other = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Select { id: crate::occurrence_token(wet), mask: false });
    frame(&mut s);
    s.begin_transform().unwrap();
    assert!(!s.operation.active(), "the transform waits for the wash capture");
    layer(&mut s, LayerAction::Select { id: crate::occurrence_token(other), mask: false });
    for _ in 0..10 { frame(&mut s); }
    assert!(!s.operation.active() && !s.content_bounds.busy(), "the transform chosen for the wet layer does not open on another layer");
}
