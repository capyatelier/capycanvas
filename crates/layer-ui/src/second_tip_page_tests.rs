fn paper() -> String { layer_core::paper::paper_asset_id("canvas") }

fn joined(s: &mut UiSession<Recorder>) -> u32 {
    set_second(s, "second_mode", f32::from(crate::tool_settings::SECOND_MODE_MASK));
    s.state.brush.preset
}

fn act(s: &mut UiSession<Recorder>, action: crate::BrushSettingsAction) { s.dispatch(UiAction::BrushSettings { action }).unwrap(); }

fn rows_of(view: &crate::BrushSettingsView, section: crate::BrushSettingsSection) -> Vec<&'static str> { view.group(section).map(shown_ids).unwrap_or_default() }

#[test]
fn a_second_tip_setting_changes_the_second_tip_alone() {
    use tool_settings::{edit_value, own_setting, value};
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let id = joined(&mut s);
    act(&mut s, crate::BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Second, asset: Some(paper()) });
    let brush = s.tools.brush(id).unwrap();
    let mut tried = 0;
    for (setting, from) in tool_settings::every_id().filter_map(|setting| Some((setting, value(&brush, setting)?))).filter(|(setting, _)| own_setting(setting).is_some()) {
        let to = if from == 1.0 { 0.0 } else { 1.0 };
        let Ok(edited) = edit_value(&brush, setting, to) else { continue };
        let restored = layer_core::BrushSnapshot { second_brush: brush.second_brush.clone(), ..edited.clone() };
        assert_eq!(restored, brush, "{setting} reaches the first tip");
        assert_eq!(value(&edited, own_setting(setting).unwrap()), value(&brush, own_setting(setting).unwrap()), "{setting}");
        assert!(tool_settings::readable_second_tip_value(setting, f64::from(to)), "{setting} opens again");
        tried += usize::from(edited != brush);
    }
    assert!(tried > 30, "{tried} settings changed the second tip");
    let lost = crate::EditingState::restore(&serde_json::json!({"tools": {"overrides": {id.to_string(): {"second_size": 0.5, "second_size@pressure#3": 0.4}}}}).to_string(), &english()).tools;
    assert!(lost.overrides[&id].contains_key("second_size@pressure#3"), "reading drops no edit of a response the brush lost");
    assert_eq!(lost.brush(id).unwrap().second_brush.unwrap().size_ratio, 0.5);
}

#[test]
fn a_backup_brings_every_second_tip_change_back() {
    let l = english();
    let later = "grain_fill_gaps@pressure#2";
    let id = second_tip_preset(|id, brush| dry_paint(id, brush) && tool_settings::value(brush, later).is_some());
    let mut tools = crate::tools::ToolMemory::default();
    let assets = vec![layer_core::LEAF_TIP_ASSET.to_string(), layer_core::SPLATTER_TIP_ASSET.to_string(), layer_core::ROUGH_BLOB_TIP_ASSET.to_string()];
    tools.set_tip(id, crate::TipTarget::Second, crate::SavedBrushTip::images(assets, layer_core::BrushTipOrder::Random)).unwrap();
    for (setting, value) in [("second_mode", 1.0), ("second_flow", 0.5), ("second_size@pressure", 0.7), (later, 0.25), ("second_tip_image_2", 0.5)] { tools.set_override(id, setting, value, &l).unwrap(); }
    tools.set_texture(id, crate::TipTarget::Second, crate::SavedBrushTexture::image(paper())).unwrap();
    tools.curves.entry(id).or_default().insert(crate::BrushCurveKey::Setting("second_size@pressure"), crate::CurveChoice::Points(vec![[0.0, 1.0], [1.0, 0.0]]));
    tools.overrides.get_mut(&id).unwrap().insert("flow@pressure#2".into(), 0.25);
    let backup = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::LibraryBackup, &l).unwrap();
    let mut restored = crate::tools::ToolMemory::default();
    crate::brush_pack::apply_restore_backup(&mut restored, &read_again(&backup), crate::brush_pack::RestoreBackupMode::Replace, &l).unwrap();
    assert_eq!(restored.overrides[&id], tools.overrides[&id]);
    for setting in ["second_flow", "second_size@pressure", later, "flow@pressure#2"] { assert!(restored.overrides[&id].contains_key(setting), "{setting}"); }
    assert_eq!(restored.second_tips.get(&id), tools.second_tips.get(&id));
    assert_eq!(restored.second_tips[&id].weight(1), 0.5);
    assert_eq!(restored.second_textures.get(&id), tools.second_textures.get(&id));
    assert!(restored.second_textures.contains_key(&id));
    assert_eq!(restored.curves.get(&id), tools.curves.get(&id));
    assert_eq!(restored.brush(id).unwrap(), tools.brush(id).unwrap());
}

#[test]
fn image_frequencies_are_left_out_while_equal_and_an_unreadable_list_counts_as_equal() {
    let (l, id) = (english(), dry_stamp());
    let assets = [layer_core::LEAF_TIP_ASSET, layer_core::SPLATTER_TIP_ASSET];
    let plain = crate::SavedBrushTip::images(assets.map(str::to_owned).to_vec(), layer_core::BrushTipOrder::Random);
    assert!(serde_json::to_value(&plain).unwrap().get("weights").is_none());
    let read = |weights: serde_json::Value| {
        let tip = serde_json::json!({"kind": "images", "assets": assets, "order": "random", "weights": weights});
        crate::EditingState::restore(&serde_json::json!({"tools": {"tips": {id.to_string(): tip}}}).to_string(), &l).tools
    };
    for unreadable in [serde_json::json!([0.5]), serde_json::json!([0.5, 1, 2]), serde_json::json!("often"), serde_json::json!([0.5, "x"]), serde_json::json!([0.5, -1]), serde_json::Value::Null] {
        let tools = read(unreadable.clone());
        assert_eq!(tools.tips.get(&id), Some(&plain), "{unreadable}");
        assert!(tools.brush(id).unwrap().tip_images.is_empty());
    }
    let tools = read(serde_json::json!([0.5, 1]));
    assert_eq!(tools.brush(id).unwrap().tip_images.iter().map(|image| image.weight).collect::<Vec<_>>(), [0.5, 1.0]);
    assert_eq!(serde_json::to_value(&tools.tips[&id]).unwrap()["weights"], serde_json::json!([0.5, 1.0]));
}

#[test]
fn a_saved_tip_without_frequencies_keeps_the_brushs_own_and_even_ones_are_saved() {
    use crate::TipTarget::Primary;
    let l = english();
    let mut tools = crate::tools::ToolMemory::default();
    let own = |tools: &crate::tools::ToolMemory, id| tools.type_tip(id, Primary).unwrap();
    let weights = |tools: &crate::tools::ToolMemory, id| tools.brush(id).unwrap().tip_images.iter().map(|image| image.weight).collect::<Vec<_>>();
    let id = second_tip_preset(|id, _| own(&tools, id).weight_at(0).is_some());
    let mut assets = own(&tools, id).assets().to_vec();
    assets.reverse();
    let saved = serde_json::json!({"tools": {"tips": {id.to_string(): {"kind": "images", "assets": assets, "order": "random"}}}});
    let read = |state: &serde_json::Value| crate::EditingState::restore(&state.to_string(), &l).tools;
    let mut reversed = weights(&tools, id);
    reversed.reverse();
    assert_eq!(weights(&read(&saved), id), reversed);
    for index in 0..assets.len() { tools.set_override(id, &format!("tip_image_{}", index + 1), 1.0, &l).unwrap(); }
    let again = read(&serde_json::json!({"tools": tools}));
    assert_eq!(serde_json::to_value(&again.tips[&id]).unwrap()["weights"], serde_json::json!(vec![1.0; assets.len()]));
    assert!(weights(&again, id).iter().all(|weight| *weight == 1.0));
}

#[test]
fn a_second_tips_texture_never_carries_a_picture_color() {
    let (l, id) = (english(), dry_stamp());
    let strip = serde_json::json!({"kind": "image", "asset": layer_core::paper::paper_asset_id(&"5".repeat(64)), "color": "picture"});
    let saved = serde_json::json!({"tools": {"overrides": {id.to_string(): {"second_mode": 1}}, "second_textures": {id.to_string(): strip}}});
    let mut tools = crate::EditingState::restore(&saved.to_string(), &l).tools;
    let brush = tools.brush(id).unwrap();
    let grain = brush.second_brush.as_ref().unwrap().brush.grain.clone().unwrap();
    assert!(grain.texture.is_some() && grain.color.is_none());
    assert!(brush.validate().is_ok());
    let colored = serde_json::from_value(strip).unwrap();
    assert!(tools.set_texture(id, crate::TipTarget::Second, colored).is_err());
}

#[test]
fn choosing_a_texture_for_one_tip_leaves_the_others_alone_and_only_the_first_is_colored() {
    use crate::{SavedBrushTexture as Texture, TipTarget::{Primary, Second}};
    use layer_core::PictureColor::Picture;
    let l = english();
    let strip = layer_core::paper::paper_asset_id(&"5".repeat(64));
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(dry_stamp(), &l).unwrap();
    tools.set_texture(id, Primary, Texture::Image { asset: strip.clone(), color: Some(Picture) }).unwrap();
    for (setting, value) in [("grain_placement", layer_core::GrainPlacement::FollowsStroke as u8), ("second_mode", tool_settings::SECOND_MODE_MASK)] {
        tools.set_override(id, setting, f32::from(value), &l).unwrap();
    }
    tools.update_default(id, &l).unwrap();
    let textures = |tools: &crate::tools::ToolMemory| {
        let brush = tools.brush(id).unwrap();
        let second = brush.second_brush.as_ref().unwrap().brush.grain.clone().unwrap_or_default();
        (brush.active_ribbon_color(), brush.grain.unwrap().texture.unwrap().0.to_string(), second.color, second.texture.map(|asset| asset.0.to_string()))
    };
    let choose = |tools: &mut crate::tools::ToolMemory, target, asset: &str| {
        tools.choose_texture(id, target, Texture::image(asset.to_owned()), &l).unwrap();
        textures(tools)
    };
    for second in [paper(), strip.clone()] {
        assert_eq!(choose(&mut tools, Second, &second), (Some(Picture), strip.clone(), None, Some(second)));
    }
    assert_eq!(choose(&mut tools, Primary, &paper()), (None, paper(), None, Some(strip.clone())));
    assert_eq!(choose(&mut tools, Primary, &strip), (Some(Picture), strip.clone(), None, Some(strip)));
}

#[test]
fn each_image_of_a_random_tip_has_a_folded_row_for_how_often_it_is_picked() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S, TipTarget};
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let id = s.state.brush.preset;
    act(&mut s, A::SetTipShape { target: TipTarget::Primary, shape: crate::BrushTipShape::Images });
    let first = s.tools.tip_of(id, TipTarget::Primary).unwrap().assets()[0].clone();
    for asset in [layer_core::LEAF_TIP_ASSET, layer_core::SPLATTER_TIP_ASSET].into_iter().filter(|asset| *asset != first) { act(&mut s, A::ToggleTipImage { target: TipTarget::Primary, asset: asset.into() }); }
    let count = s.tools.tip_of(id, TipTarget::Primary).unwrap().assets().len();
    let rows = |s: &mut UiSession<Recorder>| rows_of(&open_page(s, S::Tip), S::Tip).into_iter().filter(|id| id.starts_with("tip_image_")).count();
    act(&mut s, A::SetTipOrder { target: TipTarget::Primary, order: layer_core::BrushTipOrder::Repeat });
    assert_eq!(rows(&mut s), 0, "every image has its turn unless the order is random");
    act(&mut s, A::SetTipOrder { target: TipTarget::Primary, order: layer_core::BrushTipOrder::Random });
    assert_eq!(rows(&mut s), count);
    let before = s.tools.tip_of(id, TipTarget::Primary).unwrap();
    for frequency in [0.75, 0.5, 0.25] { set_second(&mut s, "tip_image_2", frequency); }
    act(&mut s, A::Undo);
    assert_eq!(s.tools.tip_of(id, TipTarget::Primary).unwrap(), before, "a drag is one step");
    act(&mut s, A::Redo);
    let view = open_page(&mut s, S::Tip);
    let row = view.group(S::Tip).unwrap().rows.iter().find(|row| row.setting.id == "tip_image_2").unwrap().clone();
    assert_eq!((&*row.setting.label, row.setting.value, row.changed, row.basic), ("Image 2 frequency", 0.25, true, false));
    assert!(!s.tools.overrides.get(&id).is_some_and(|values| values.contains_key("tip_image_2")), "the frequency lives in the tip");
    let second = s.tools.tip_of(id, TipTarget::Primary).unwrap().assets()[1].clone();
    let weight_of = |s: &UiSession<Recorder>, asset: &str| { let tip = s.tools.tip_of(id, TipTarget::Primary).unwrap(); tip.assets().iter().position(|name| name == asset).map(|index| tip.weight(index)) };
    act(&mut s, A::ToggleTipImage { target: TipTarget::Primary, asset: first });
    assert_eq!(weight_of(&s, &second), Some(0.25), "a frequency stays with its image");
    let recipe = as_recipe(&s.tools.brush(id).unwrap());
    let kept = recipe.main.tip.images.iter().filter(|image| image.weight == Some(0.25)).count();
    assert_eq!(kept, 1, "a saved brush keeps it");
    s.dispatch(UiAction::ResetToolSetting { id: "tip_image_1".into() }).unwrap();
    assert_eq!(weight_of(&s, &second), Some(1.0));
}

#[test]
fn a_saved_second_tip_that_follows_the_stroke_paints_the_same_before_and_after_the_first_new_amount() {
    use tool_settings::{edit_value, value};
    let mut tried = 0;
    for preset in DefaultBrushPreset::ALL {
        let id = preset as u32;
        let default = crate::ToolMemory::default().brush(id).unwrap();
        if !default.is_stamp() { continue; }
        for follows in [0.0f32, 1.0] {
            let saved = serde_json::json!({"tools": {"overrides": {id.to_string(): {"second_mode": 1, "second_follow": follows}}}});
            let mut tools = crate::EditingState::restore(&saved.to_string(), &english()).tools;
            assert_eq!(tools.overrides[&id].get("second_follow"), Some(&follows), "reading keeps the saved choice");
            let before = tools.brush(id).unwrap();
            assert_eq!(before.second_brush.as_ref().unwrap().brush.shape.follow_direction, follows, "{preset:?}");
            if value(&before, "second_follow_twist").is_none() { continue; }
            tools.set_override(id, "second_follow_twist", 0.35, &english()).unwrap();
            assert_eq!(tools.brush(id).unwrap(), edit_value(&before, "second_follow_twist", 0.35).unwrap(), "{preset:?} {follows}");
            assert!(!tools.overrides[&id].contains_key("second_follow"), "the amounts replace the choice");
            tools.set_override(id, "second_follow_twist", value(&before, "second_follow_twist").unwrap(), &english()).unwrap();
            assert_eq!(tools.brush(id).unwrap(), before, "{preset:?} {follows}");
            tried += 1;
        }
    }
    assert!(tried > 20);
}

#[test]
fn a_second_tip_response_draws_its_own_curve_and_never_the_shared_one() {
    use crate::{BrushCurveKey as K, BrushSettingsAction as A, BrushSettingsSection as S, PenInput};
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let id = joined(&mut s);
    set_second(&mut s, "second_size@pressure", 0.8);
    let curves = |s: &UiSession<Recorder>| {
        let brush = s.engine.configured_brush();
        let of = |tip| tool_settings::rules(brush, tip).iter().filter(|rule| rule.sensor == layer_core::BrushSensor::Pressure && !tool_settings::falls_off(rule)).map(|rule| rule.curve).collect::<Vec<_>>();
        (of(crate::TipTarget::Primary), of(crate::TipTarget::Second))
    };
    let (first, second) = curves(&s);
    assert_eq!(second, [layer_core::BrushCurve::LINEAR]);
    let points = vec![[0.0, 1.0], [1.0, 0.0]];
    act(&mut s, A::SetPenCurve { key: K::Input(PenInput::Pressure), points: points.clone() });
    assert_eq!(curves(&s).1, second, "the shared curve belongs to the first tip");
    act(&mut s, A::Undo);
    act(&mut s, A::SetPenCurve { key: K::Setting("second_size@pressure"), points });
    assert_eq!(curves(&s).0, first);
    assert_ne!(curves(&s).1, second);
    let view = open_page(&mut s, S::Pen);
    let input = view.pen.active.iter().find(|input| input.input == PenInput::Pressure).unwrap();
    assert!(input.bindings.iter().any(|binding| &*binding.name == "② Size" && binding.label == binding.name));
    let edited = s.tools.brush(id).unwrap();
    let mut restored = crate::EditingState::restore(&serde_json::to_string(&crate::EditingState { tools: s.tools.clone(), ..Default::default() }).unwrap(), &english()).tools;
    assert_eq!(restored.brush(id).unwrap(), edited);
    restored.clear_changes(id);
    assert_ne!(restored.brush(id).unwrap(), edited);
}

#[test]
fn two_colors_offers_neither_a_texture_nor_pen_responses_for_the_second_tip() {
    use crate::{BrushSettingsSection as S, TipTarget};
    let mut s = open_second_tip_editor(dry_paint, wet);
    let id = joined(&mut s);
    act(&mut s, crate::BrushSettingsAction::SelectTextureImage { target: TipTarget::Second, asset: Some(paper()) });
    set_second(&mut s, "second_size@pressure", 0.5);
    let own = |view: &crate::BrushSettingsView| rows_of(view, S::SecondTip).into_iter().filter(|id| tool_settings::own_setting(id).is_some() || id.contains('@')).count();
    assert!(own(&open_page(&mut s, S::SecondTip)) > 10);
    set_second(&mut s, "second_mode", f32::from(tool_settings::SECOND_MODE_TWO_COLORS));
    let view = open_page(&mut s, S::SecondTip);
    let group = view.group(S::SecondTip).unwrap();
    let works: Vec<_> = group.rows.iter().filter(|row| row.enabled).map(|row| row.setting.id).chain(group.choices.iter().filter(|choice| choice.enabled).filter_map(|choice| choice.id())).collect();
    assert_eq!(works, ["second_strength", "second_mode"]);
    let texture = view.second_texture_well.as_ref().unwrap();
    assert!(texture.pictures.tiles.iter().all(|tile| !tile.enabled && &*tile.tooltip == "Works when Mode isn't Two colors"));
    assert!(view.more.iter().all(|more| more.set.is_empty()), "a texture that isn't painted is not named");
    assert!(s.tools.second_textures.contains_key(&id), "the texture waits for the next mode");
}

#[test]
fn a_second_tips_texture_stays_in_its_fold_and_its_rows_name_the_pen_inputs_they_answer() {
    use crate::{BrushSettingsAction as A, BrushSettingsFold, BrushSettingsSection as S, TipTarget};
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    joined(&mut s);
    act(&mut s, A::SelectTextureImage { target: TipTarget::Second, asset: Some(paper()) });
    set_second(&mut s, "second_size@pressure", 0.5);
    set_second(&mut s, "second_grain_depth@tilt", 0.5);
    set_second(&mut s, "second_grain_scale", 2.0);
    act(&mut s, A::More { section: S::SecondTip, fold: BrushSettingsFold::Texture });
    let view = open_page(&mut s, S::SecondTip);
    let texture = |ids: Vec<&'static str>| ids.into_iter().filter(|id| tool_settings::own_texture_setting(id).is_some()).collect::<Vec<_>>();
    assert_eq!(texture(view.shown.iter().flat_map(shown_ids).collect()), [""; 0]);
    let fold = view.more.iter().find(|more| more.fold == BrushSettingsFold::Texture).unwrap();
    let folded = shown_ids(&fold.page);
    assert!(folded.starts_with(&["second_grain_placement", "second_grain_mode", "second_grain_depth"]) && texture(folded.clone()) == folded, "{folded:?}");
    let inputs = |id: &str| view.group(S::SecondTip).unwrap().rows.iter().find(|row| row.setting.id == id).unwrap().setting.details.inputs.clone();
    assert_eq!((inputs("second_size"), inputs("second_grain_depth"), inputs("second_flow")), (vec![crate::PenInput::Pressure], vec![crate::PenInput::Tilt], vec![]));
}

#[test]
fn a_brush_made_with_two_colors_takes_a_textured_second_tip_and_goes_back() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S, TipTarget};
    let two_colors = tool_settings::SECOND_MODE_TWO_COLORS;
    let mut s = open_second_tip_editor(|_, brush| tool_settings::second_mode_code(brush) == two_colors, |_, _| {});
    let id = joined(&mut s);
    act(&mut s, A::SelectTextureImage { target: TipTarget::Second, asset: Some(paper()) });
    let depth = |s: &mut UiSession<Recorder>| {
        let row = open_page(s, S::SecondTip).group(S::SecondTip).unwrap().rows.iter().find(|row| row.setting.id == "second_grain_depth").unwrap().clone();
        (row.enabled, row.changed, row.setting.value)
    };
    let (_, _, own) = depth(&mut s);
    set_second(&mut s, "second_grain_depth", 0.35);
    assert_eq!(depth(&mut s), (true, true, 0.35));
    act(&mut s, A::ResetSetting { id: "second_grain_depth".into() });
    assert_eq!(depth(&mut s), (true, false, own));
    set_second(&mut s, "second_mode", f32::from(two_colors));
    assert!(!s.tools.overrides.get(&id).is_some_and(|values| values.contains_key("second_mode")), "Two colors is the brush's own mode");
    assert!(s.engine.configured_brush().second_brush.is_none() && s.engine.configured_brush().second_color.is_some());
}

#[test]
fn a_second_tip_keeps_its_texture_responses_and_frequencies_in_the_last_stroke_and_in_a_saved_brush() {
    use crate::{BrushSettingsAction as A, TipTarget::Second};
    let two_colors = |_: u32, brush: &layer_core::BrushSnapshot| tool_settings::second_mode_code(brush) == tool_settings::SECOND_MODE_TWO_COLORS;
    for made_for in [dry_paint as fn(u32, &layer_core::BrushSnapshot) -> bool, two_colors] {
        let mut s = open_second_tip_editor(made_for, |_, _| {});
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        joined(&mut s);
        act(&mut s, A::SelectTextureImage { target: Second, asset: Some(paper()) });
        act(&mut s, A::SetTipShape { target: Second, shape: crate::BrushTipShape::Images });
        for asset in [layer_core::LEAF_TIP_ASSET, layer_core::SPLATTER_TIP_ASSET] { act(&mut s, A::ToggleTipImage { target: Second, asset: asset.into() }); }
        act(&mut s, A::SetTipOrder { target: Second, order: layer_core::BrushTipOrder::Random });
        for (setting, value) in [("second_tip_image_2", 0.25), ("second_flow", 0.5), ("second_size@pressure", 0.4), ("second_grain_depth", 0.35)] { set_second(&mut s, setting, value); }
        let chosen = s.engine.configured_brush().second_brush.clone().unwrap();
        assert!(chosen.brush.grain.is_some() && chosen.brush.tip_images.iter().any(|image| image.weight == 0.25) && !chosen.brush.mappings.is_empty());
        draw_live_stroke(&mut s, 10_000_000);
        let painted = |s: &UiSession<Recorder>| s.engine.live_edit_accepted_brush().unwrap().second_brush.clone();
        assert_eq!(painted(&s).as_ref(), Some(&chosen));
        for (at, action, second) in [(100_000_000, A::ResetAll, None), (140_000_000, A::Undo, Some(&chosen))] {
            act(&mut s, action);
            live_frame(&mut s, at);
            live_frame(&mut s, at + 16_000_000);
            assert_eq!(painted(&s).as_ref().filter(|second| second.join.is_active()), second);
        }
        act(&mut s, A::SaveAsNew);
        let id = s.state.brush.preset;
        assert!(!s.tools.overrides.contains_key(&id) && !s.tools.second_textures.contains_key(&id) && !s.tools.second_tips.contains_key(&id));
        let saved = s.tools.brush(id).unwrap().second_brush.unwrap();
        let paints = |second: &layer_core::BrushSecond| (second.join, second.strength, second.brush.tip.clone(), second.brush.tip_images.clone(), second.brush.flow, second.brush.grain.clone(), second.brush.mappings.clone());
        assert_eq!(paints(&saved), paints(&chosen));
    }
}

#[test]
fn the_other_engines_fold_their_authors_settings_away() {
    use crate::BrushSettingsSection as S;
    for (preset, section, setting, label, value) in [
        (DefaultBrushPreset::WatercolorWash, S::Watercolor, "watercolor_ridge", "Darker lines", 2.0),
        (DefaultBrushPreset::WatercolorWash, S::Tip, "streak_count", "Number of streaks", 60.0),
        (DefaultBrushPreset::Pencil, S::Material, "point_softness", "Point softness", 0.4),
        (DefaultBrushPreset::Pencil, S::Material, "point_corner", "Point corners", 0.5),
        (DefaultBrushPreset::Pencil, S::Material, "point_shift", "Shift shading", -0.5),
        (DefaultBrushPreset::SoftBlender, S::Blender, "blend_lift", "Lift paint", 0.5),
        (DefaultBrushPreset::BristleBlender, S::Blender, "streak_fineness", "Fine streaks", 0.15),
        (DefaultBrushPreset::BlendingKnife, S::Texture, "blend_pressure", "Paper contact", 0.5),
        (DefaultBrushPreset::BlendingKnife, S::Texture, "blend_contact_softness", "Contact softness", 0.5),
        (DefaultBrushPreset::BlendingKnife, S::Texture, "blend_rim", "Blend less at edges", 0.9),
        (DefaultBrushPreset::LiquifyPush, S::Blending, "alpha_threshold", "Threshold", 0.5),
        (DefaultBrushPreset::GPen, S::Tip, "streak_strength", "Streak strength", 0.5),
        (DefaultBrushPreset::GPen, S::Tip, "edge_scale_px", "Blot size", 12.0),
        (DefaultBrushPreset::GPen, S::Stroke, "ink_depletion", "Paint fade", 0.02),
        (DefaultBrushPreset::Pencil, S::Texture, "paper_pressure", "Fill speed", 0.5),
        (DefaultBrushPreset::WatercolorWash, S::Stroke, "watercolor_flow", "Flow", 0.5),
        (DefaultBrushPreset::WatercolorWash, S::Mixing, "watercolor_pull_scale", "Pickup multiplier", 2.0),
        (DefaultBrushPreset::WatercolorWash, S::Blending, "opacity", "Opacity", 0.5),
    ] {
        let mut s = open_brush_settings(preset);
        let row = |s: &mut UiSession<Recorder>| open_page(s, section).group(section).unwrap().rows.iter().find(|row| row.setting.id == setting).cloned();
        let before = row(&mut s).unwrap_or_else(|| panic!("{setting}"));
        assert_eq!((&*before.setting.label, before.basic, before.changed), (label, false, false), "{setting}");
        set_second(&mut s, setting, value);
        let after = row(&mut s).unwrap();
        assert!(after.changed && after.setting.value == value, "{setting}");
        let id = s.state.brush.preset;
        assert_eq!(tool_settings::value(&s.tools.brush(id).unwrap(), setting), Some(value));
    }
    let view = open_page(&mut open_brush_settings(DefaultBrushPreset::Paintbrush), S::Tip);
    assert!(!["streak_count", "watercolor_ridge", "point_softness"].iter().any(|id| view.sections.iter().any(|group| shown_ids(group).contains(id))));
}

fn pair_of(s: &UiSession<Recorder>, id: &str) -> [f32; 2] {
    let brush = s.engine.configured_brush();
    [id.to_owned(), format!("second_{id}")].map(|id| tool_settings::value(brush, &id).unwrap())
}

fn open_with_settings_bar(preset: DefaultBrushPreset) -> UiSession<Recorder> {
    let mut s = sketch_session();
    s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
    admit_settings_bar(&mut s, 96.0);
    s
}

fn from_surface(s: &mut UiSession<Recorder>, surface: ControlSurface, action: UiAction) {
    let action = s.test_controls().wrap_action(surface, action.clone()).unwrap_or_else(|| panic!("{surface:?} offers {action:?}"));
    s.dispatch(action).unwrap();
}

fn drag_setting(s: &mut UiSession<Recorder>, surface: ControlSurface, contact: u64, id: &str, values: &[f32], end: ContactPhase) {
    let contact = UiSession::<Recorder>::test_contact_id(contact);
    let act = |phase, value| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
    let source = s.test_controls().find_action(surface, &UiAction::SetToolSetting { id: id.into(), value: 0.0 }).unwrap();
    let turn = s.state.phone.turn_generation;
    s.dispatch(ControlInput::down(source, contact, turn, act(ContactPhase::Down, None))).unwrap();
    for &value in values { s.dispatch(ControlInput::moved(contact, act(ContactPhase::Move, Some(value)))).unwrap(); }
    s.dispatch(if end == ContactPhase::Cancel { ControlInput::cancel(contact) } else { ControlInput::up(contact, act(end, None)) }).unwrap();
}

#[test]
fn the_bar_and_panel_move_both_tips_and_brush_settings_moves_one() {
    let brush = DefaultBrushPreset::Crosshatch;
    let mut s = open_with_settings_bar(brush);
    let near = |a: [f32; 2], b: [f32; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
    let stock = pair_of(&s, "grain_scale");
    let ratio = stock[1] / stock[0];
    from_surface(&mut s, ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "grain_scale".into(), value: stock[0] * 1.5 });
    assert!(near(pair_of(&s, "grain_scale"), [stock[0] * 1.5, stock[1] * 1.5]), "{:?}", pair_of(&s, "grain_scale"));

    let limit = s.state.tool_settings.iter().find(|setting| setting.id == "grain_scale").unwrap().numeric.clone();
    for surface in [ControlSurface::SettingsBar, ControlSurface::ToolPanel] {
        let before = pair_of(&s, "grain_scale");
        drag_setting(&mut s, surface, 40, "grain_scale", &[limit.max as f32, limit.min as f32, stock[0]], ContactPhase::Up);
        assert!(near(pair_of(&s, "grain_scale"), stock), "{surface:?} keeps the difference after both ends of the slider: {before:?} {:?}", pair_of(&s, "grain_scale"));
        drag_setting(&mut s, surface, 41, "grain_scale", &[stock[0] * 2.0], ContactPhase::Cancel);
        assert!(near(pair_of(&s, "grain_scale"), stock), "{surface:?} puts both tips back when a drag is cancelled");
    }

    let angles = pair_of(&s, "grain_rotation");
    from_surface(&mut s, ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "grain_rotation".into(), value: angles[0] + 0.5 });
    let turned = pair_of(&s, "grain_rotation");
    let apart = |[a, b]: [f32; 2]| (b - a).rem_euclid(std::f32::consts::TAU);
    assert!((apart(turned) - apart(angles)).abs() < 1e-4, "{angles:?} {turned:?}");

    act(&mut s, crate::BrushSettingsAction::Open);
    open_page(&mut s, crate::BrushSettingsSection::Texture);
    from_surface(&mut s, ControlSurface::BrushSettings, UiAction::SetToolSetting { id: "grain_scale".into(), value: stock[0] * 2.0 });
    assert!(near(pair_of(&s, "grain_scale"), [stock[0] * 2.0, stock[1]]), "Brush Settings moves the first tip alone");
    act(&mut s, crate::BrushSettingsAction::Close);
    admit_settings_bar(&mut s, 96.0);
    from_surface(&mut s, ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "grain_scale".into(), value: stock[0] });
    assert!(near(pair_of(&s, "grain_scale"), [stock[0], stock[1] * 0.5]), "the bar keeps the new difference");
    assert!(ratio > 0.0);

    act(&mut s, crate::BrushSettingsAction::Open);
    act(&mut s, crate::BrushSettingsAction::ResetSetting { id: "grain_scale".into() });
    s.dispatch(UiAction::ResetToolSetting { id: "grain_rotation".into() }).unwrap();
    assert_eq!((pair_of(&s, "grain_scale"), pair_of(&s, "grain_rotation")), (stock, angles));
    assert!(!s.tools.has_changes(brush as u32), "a reset leaves nothing changed on either tip");
    set_second(&mut s, "second_grain_scale", stock[1] * 1.2);
    assert!(near(pair_of(&s, "grain_scale"), [stock[0], stock[1] * 1.2]), "a second tip setting changes only the second tip");
}

#[test]
fn the_panel_leaves_the_second_tips_strength_edges_and_taper_alone() {
    use tool_settings::{ANTI_ALIASING, TAPER, beside, other_tip, supports, value};
    let brush = crate::tools::defaults(DefaultBrushPreset::PowderPastel);
    for id in ["rotation_jitter", "hardness", "grain_depth", "grain_depth@random", "tip_image_1", "tip_image_2", "scatter_across@pressure"] {
        assert!(!supports(&brush, id) || other_tip(id, &brush).is_some(), "{id} moves both tips");
    }
    for id in ["size", "flow", "opacity", "opacity@pressure", "alpha_threshold", ANTI_ALIASING, TAPER] {
        assert_eq!(other_tip(id, &brush), None, "{id} moves the first tip only");
    }
    let turning = value(&brush, "second_rotation_jitter").unwrap();
    assert!(turning > 1.0, "{turning}");
    for (from, value, moved) in [([1.0, turning], 0.0, 0.0), ([1.0, turning], 1.0, turning), ([0.0, 1.0], 1.0, 1.0)] {
        assert_eq!(beside(&brush, "second_rotation_jitter", from, value), moved, "{from:?} {value}");
    }
}

#[test]
fn the_live_last_stroke_edit_moves_both_tips_and_undoes_both() {
    let mut s = open_brush_settings(DefaultBrushPreset::Crosshatch);
    let stock = pair_of(&s, "grain_scale");
    s.edit_last_stroke.enabled = true;
    drag_setting(&mut s, ControlSurface::ToolPanel, 50, "grain_scale", &[stock[0] * 1.25, stock[0] * 1.5], ContactPhase::Up);
    let moved = pair_of(&s, "grain_scale");
    assert!((moved[0] / stock[0] - 1.5).abs() < 1e-4 && (moved[1] / stock[1] - 1.5).abs() < 1e-4, "{stock:?} {moved:?}");
    drag_setting(&mut s, ControlSurface::ToolPanel, 51, "grain_scale", &[stock[0] * 2.0], ContactPhase::Cancel);
    assert_eq!(pair_of(&s, "grain_scale"), moved);
    act(&mut s, crate::BrushSettingsAction::Undo);
    assert_eq!(pair_of(&s, "grain_scale"), stock);
}

#[test]
fn the_two_tip_menus_stand_beside_their_sliders_in_the_tool_panel() {
    use crate::{BrushSettingsAction, ToolPanelRow};
    let rows = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.iter().filter_map(|row| match row {
        ToolPanelRow::Option(ToolOption::Choice { id, .. }, _) => Some(*id),
        ToolPanelRow::Number(number) => Some(number.setting.id),
        _ => None,
    }).collect::<Vec<_>>();
    let follows = |rows: &[&str], id: &str, before: &str| rows.iter().position(|row| *row == id).is_some_and(|at| at > 0 && rows[at - 1] == before);
    let mut s = open_brush_settings(DefaultBrushPreset::CalligraphyPen);
    assert!(follows(&rows(&s), "angle_follow", "angle"), "{:?}", rows(&s));
    from_surface(&mut s, ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "angle_follow".into(), value: 2.0 });
    assert_eq!(tool_settings::value(s.engine.configured_brush(), "follow_tilt"), Some(1.0));
    act(&mut s, BrushSettingsAction::ResetSetting { id: "angle_follow".into() });
    assert!(!s.tools.has_changes(DefaultBrushPreset::CalligraphyPen as u32));
    act(&mut s, BrushSettingsAction::ShowInToolPanel { setting: "angle_follow".into() });
    assert!(!rows(&s).contains(&"angle_follow"), "the eye takes the menu out of the panel");

    let s = open_brush_settings(DefaultBrushPreset::Spotter);
    assert!(follows(&rows(&s), "grain_placement", "grain_repeat_length"), "{:?}", rows(&s));
}

#[test]
fn thinnest_line_saves_as_size_by_pressure_and_resets_with_it() {
    let brush = DefaultBrushPreset::GPen;
    let mut s = open_brush_settings(brush);
    let stock = s.engine.configured_brush().clone();
    from_surface(&mut s, ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "thinnest_line".into(), value: 0.4 });
    let saved: Vec<_> = s.tools.overrides[&(brush as u32)].keys().map(String::as_str).collect();
    assert_eq!(saved, ["size@pressure"]);
    drag_setting(&mut s, ControlSurface::ToolPanel, 60, "thinnest_line", &[0.6, 0.9], ContactPhase::Cancel);
    assert!((tool_settings::value(s.engine.configured_brush(), "thinnest_line").unwrap() - 0.4).abs() < 1e-3);
    s.dispatch(UiAction::ResetToolSetting { id: "thinnest_line".into() }).unwrap();
    assert_eq!(*s.engine.configured_brush(), stock);
    assert!(!s.tools.has_changes(brush as u32));
}

#[test]
fn a_second_tip_works_in_the_style_of_its_brush() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S, TipTarget};
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let styles = |s: &UiSession<Recorder>| [TipTarget::Primary, TipTarget::Second].map(|tip| tool_settings::words::is_procreate_style(tool_settings::part(s.engine.configured_brush(), tip).unwrap()));
    act(&mut s, A::SetStampStyle { procreate: true });
    let id = joined(&mut s);
    assert_eq!(styles(&s), [true, true], "a new second tip takes the style of the brush");
    assert!(rows_of(&open_page(&mut s, S::SecondTip), S::SecondTip).contains(&"second_run_out"));
    set_second(&mut s, "second_mode", f32::from(tool_settings::SECOND_MODE_OFF));
    assert!(s.tools.overrides[&id].keys().all(|setting| !setting.starts_with("second_")), "turning the second tip off leaves nothing behind");
    joined(&mut s);
    act(&mut s, A::SelectTextureImage { target: TipTarget::Second, asset: Some(paper()) });
    for (setting, value) in [("second_grain_mode", f32::from(layer_core::GrainBlendMode::LinearBurn as u8)), ("second_wet_edge", 0.4)] {
        set_second(&mut s, setting, value);
        assert_eq!(tool_settings::value(&s.tools.brush(id).unwrap(), setting), Some(value));
    }
    act(&mut s, A::SetStampStyle { procreate: false });
    assert_eq!(styles(&s), [false, false]);
    act(&mut s, A::SetStampStyle { procreate: true });
    act(&mut s, A::ResetSetting { id: "brush_type".into() });
    assert!(s.tools.overrides[&id].keys().all(|setting| !tool_settings::words::is_style(setting)));
}

#[test]
fn a_second_tips_pressure_curves_are_its_own_and_open_again() {
    use crate::{BrushCurveKey as K, BrushSettingsAction as A, BrushSettingsSection as S, PenInput, TipTarget};
    use layer_core::ResponseChannel as C;
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    act(&mut s, A::SetStampStyle { procreate: true });
    let id = joined(&mut s);
    let points = vec![[0.0, 1.0], [1.0, 0.25]];
    let keys = [C::PressureOverall, C::SizeJitter, C::PressureOpacity].map(|channel| K::of_channel(TipTarget::Second, channel).unwrap());
    assert_eq!(keys.map(K::as_str), ["second_pressure", "second_size_jitter@pressure", "second_opacity@pressure"]);
    for key in keys { act(&mut s, A::SetPenCurve { key, points: points.clone() }); }
    let drawn = |brush: &layer_core::BrushSnapshot| [TipTarget::Primary, TipTarget::Second].map(|tip| {
        let curves = tool_settings::part(brush, tip).unwrap().natural_curves.clone().unwrap();
        [C::PressureOverall, C::SizeJitter, C::PressureOpacity].map(|channel| curves.table(channel).is_some())
    });
    assert_eq!(drawn(s.engine.configured_brush()), [[false; 3], [true; 3]]);
    let view = open_page(&mut s, S::Pen);
    let menu = view.pen.active.iter().find(|input| input.input == PenInput::Pressure).unwrap().curve_menu.clone().unwrap();
    assert_eq!(menu.choices.iter().map(|choice| &*choice.label).take(2).collect::<Vec<_>>(), ["Shared curve", "Second tip"]);
    let edited = s.tools.brush(id).unwrap();
    let restored = crate::EditingState::restore(&serde_json::to_string(&crate::EditingState { tools: s.tools.clone(), ..Default::default() }).unwrap(), &english()).tools;
    assert_eq!(restored.brush(id).unwrap(), edited);
    act(&mut s, A::SaveAsNew);
    assert_ne!(s.state.brush.preset, id);
    let saved = s.tools.brush(s.state.brush.preset).unwrap();
    assert_eq!((drawn(&saved), s.tools.curves.get(&s.state.brush.preset)), (drawn(&edited), None));
    act(&mut s, A::ResetSetting { id: "second_size_jitter".into() });
    assert_eq!(drawn(s.engine.configured_brush())[1], [true; 3], "the saved brush keeps its own curve");
    act(&mut s, A::SetPenCurve { key: keys[1], points: vec![[0.0, 0.5], [1.0, 1.0]] });
    act(&mut s, A::ResetSetting { id: "second_size_jitter".into() });
    assert_eq!(s.tools.brush(s.state.brush.preset).unwrap(), saved);
}

#[test]
fn a_second_tip_tapers_by_its_own_choice_once_pressure_changes_its_size() {
    use crate::BrushSettingsAction as A;
    use layer_core::TaperMode;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    joined(&mut s);
    let tapers = |s: &UiSession<Recorder>| { let brush = s.engine.configured_brush(); [brush.taper, brush.second_brush.as_ref().unwrap().brush.taper] };
    let (stock, before) = (tapers(&s), s.tools.overrides.clone());
    let ids = ["second_size@pressure", "second_taper", "second_taper_start_widths", "second_taper_pointiness"];
    assert!(!tool_settings::supports(s.engine.configured_brush(), ids[1]));
    for (id, value) in ids.into_iter().zip([0.5, f32::from(TaperMode::Fixed as u8), 3.0, 0.75]) { set_second(&mut s, id, value); }
    let [first, second] = tapers(&s);
    assert_eq!((first, second.mode, second.fixed_widths[0], second.pointiness), (stock[0], TaperMode::Fixed, 3.0, 0.75));
    for id in [ids[2], ids[3], ids[1], ids[0]] { act(&mut s, A::ResetSetting { id: id.into() }); }
    assert_eq!((tapers(&s), &s.tools.overrides), (stock, &before));
}

#[test]
fn the_point_of_a_pencil_shows_one_tilt_at_a_time_and_resets_all_three() {
    use crate::BrushSettingsSection as S;
    let mut s = open_brush_settings(DefaultBrushPreset::Pencil);
    let own = s.engine.configured_brush().clone();
    open_page(&mut s, S::Material);
    let row = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("point_shape").cloned().unwrap();
    let shown = |row: &crate::BrushSettingRow| row.pen_rows().map(|part| part.setting.id).collect::<Vec<_>>();
    let tilt = |s: &mut UiSession<Recorder>, tilt| s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::PointTilt { tilt } });
    let start = row(&s);
    assert_eq!(shown(&start), ["point_upright_length", "point_upright_width", "point_upright_lighten_mark", "point_upright_lighten_edge", "point_upright_edge_fade"]);
    assert_eq!((start.only_opens, start.basic, start.changed, start.in_tool_panel), (true, false, false, None));
    tilt(&mut s, 2).unwrap();
    assert_eq!(shown(&row(&s))[..2], ["point_side_length", "point_side_width"]);
    s.dispatch(UiAction::SetToolSetting { id: "point_side_width".into(), value: 0.25 }).unwrap();
    assert_eq!(row(&s).pen_rows().map(|part| (part.setting.id, part.setting.value)).nth(1), Some(("point_side_width", 0.25)));
    tilt(&mut s, 0).unwrap();
    let back = row(&s);
    assert_eq!((shown(&back), back.changed), (shown(&start), true));
    assert!(back.pen_rows().all(|part| !part.changed));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::ResetSetting { id: "point_shape".into() } }).unwrap();
    assert_eq!(s.engine.configured_brush(), &own);
    assert!(!row(&s).changed);
    assert!(tilt(&mut s, 3).is_err());
    assert!(!s.state.tool_settings.iter().any(|setting| setting.id == "point_shape"));
}

#[test]
fn a_point_with_corners_of_its_own_shifts_its_shading_once_they_are_gone() {
    let mut s = open_brush_settings(DefaultBrushPreset::PastelBlock);
    let point = |s: &UiSession<Recorder>| ["point_corner", "point_shift"].map(|id| tool_settings::value(s.engine.configured_brush(), id).unwrap());
    let [corners, _] = point(&s);
    assert!(corners > 0.0);
    for (id, value, shown) in [("point_corner", 0.0, [0.0, 0.0]), ("point_shift", 0.3, [0.0, 0.3]), ("point_corner", 0.5, [0.5, 0.0]), ("point_corner", 0.0, [0.0, 0.3])] {
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        assert_eq!(point(&s), shown, "{id} {value}");
    }
}
