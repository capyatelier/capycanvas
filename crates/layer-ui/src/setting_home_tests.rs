const ONE_BRUSH_OF_EACH_KIND: [DefaultBrushPreset; 9] = {
    use DefaultBrushPreset::*;
    [GPen, Pencil, Airbrush, Spray, OilFineRound, WatercolorWash, SoftBlender, LiquifyPush, Eraser]
};

fn assert_every_setting_has_one_home(s: &UiSession<Recorder>, case: &str) {
    use crate::BrushSettingsSection as S;
    let view = s.state.brush_settings.as_ref().unwrap();
    let mut homes = std::collections::BTreeMap::<&str, Vec<S>>::new();
    for group in view.sections.iter().filter(|group| group.section != S::Main) {
        for id in shown_ids(group) { homes.entry(id).or_default().push(group.section); }
    }
    let panel = s.state.tool_settings_panel();
    let options = panel.rows.iter().filter_map(|row| match row {
        ToolPanelRow::Option(crate::ToolOption::Checklist { id, .. } | crate::ToolOption::Choice { id, .. }, _) => Some(*id),
        ToolPanelRow::Segmented { items, .. } if items.iter().any(|item| tool_settings::color_mixing(item.command).is_some()) => Some(tool_settings::COLOR_MIXING),
        _ => None,
    });
    let brush = s.engine.configured_brush();
    let ids: std::collections::BTreeSet<_> = view.group(S::Main).map(shown_ids).unwrap_or_default().into_iter()
        .chain(options).chain(panel.numbers().map(|number| number.setting.id))
        .chain(s.state.tool_settings.iter().map(|setting| setting.id))
        .chain(tool_settings::panel_defaults(s.state.brush.base, brush, &s.state.tool_settings))
        .chain(s.brush_ring_settings().iter().map(|setting| setting.id))
        .chain(homes.keys().copied())
        .collect();
    for id in ids {
        assert_eq!(homes.get(id).map_or(0, Vec::len), 1, "{case}: {id} is on {:?}", homes.get(id));
    }
}

#[test]
fn every_setting_on_main_or_in_the_tool_panel_lives_on_one_other_page() {
    for preset in DefaultBrushPreset::ALL {
        let mut s = open_brush_settings(preset);
        assert_every_setting_has_one_home(&s, &format!("{preset:?}"));
        let every = s.state.tool_settings.iter().map(|setting| setting.id).chain(tool_settings::CHOICES.iter().map(|choice| choice.id)).chain([tool_settings::TAPER]);
        let every = every.map(str::to_owned).collect();
        s.mutate_session(|m| m.tools.panel.insert(preset as u32, every)).unwrap();
        s.refresh_tools();
        assert_every_setting_has_one_home(&s, &format!("{preset:?} with every setting in the Tool panel"));
    }
}

#[test]
fn every_setting_lives_on_one_page_whatever_the_brush_type() {
    for preset in ONE_BRUSH_OF_EACH_KIND {
        let mut s = open_brush_settings(preset);
        if s.retouching() { continue; }
        for brush_type in crate::BrushType::ALL {
            edit_brush(&mut s, crate::BrushSettingsAction::SetType { brush_type });
            if s.state.brush.preset != preset as u32 {
                s = open_brush_settings(preset);
                continue;
            }
            assert_every_setting_has_one_home(&s, &format!("{preset:?} as {brush_type:?}"));
        }
    }
}

#[test]
fn size_strength_and_the_edge_are_where_a_painter_looks_for_them() {
    use crate::BrushSettingsSection as S;
    let page = |preset, section| {
        let mut s = open_brush_settings(preset);
        shown_ids(&open_page(&mut s, section).shown[0])
    };
    let tip = page(DefaultBrushPreset::GPen, S::Tip);
    assert_eq!(tip[..2], ["size", "screen_size"]);
    let hardness = tip.iter().position(|id| *id == "hardness").unwrap();
    assert_eq!(tip[hardness + 1], "anti_aliasing");
    for (preset, strength) in [(DefaultBrushPreset::GPen, "flow"), (DefaultBrushPreset::LiquifyPush, "strength"), (DefaultBrushPreset::WatercolorWash, "watercolor_strength")] {
        assert_eq!(page(preset, S::Stroke)[0], strength, "{preset:?}");
    }
}

#[test]
fn search_lists_every_setting_once() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    for preset in ONE_BRUSH_OF_EACH_KIND {
        let mut s = open_brush_settings(preset);
        let view = s.state.brush_settings.as_ref().unwrap();
        let labels: Vec<_> = view.group(S::Main).unwrap().items().into_iter().map(|item| match item {
            crate::BrushSettingsItem::Row(row) => (row.setting.id, row.setting.label.to_string()),
            crate::BrushSettingsItem::Choice(choice) => (choice.id().unwrap(), choice.name().unwrap().to_string()),
            crate::BrushSettingsItem::Color(color) => (color.id, color.label.to_string()),
        }).chain([("size", "e".into())]).collect();
        for (id, query) in labels {
            edit_brush(&mut s, A::Search { query: query.clone() });
            let found: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter().flat_map(shown_ids).collect();
            assert!(found.contains(&id), "{preset:?} {query}: {found:?}");
            for id in &found { assert_eq!(found.iter().filter(|other| *other == id).count(), 1, "{preset:?} {query}: {id}"); }
        }
    }
}

#[test]
fn one_changed_setting_of_any_kind_counts_once() {
    use crate::{BrushSettingsAction as A, BrushTipShape, TipTarget};
    let set = |id: &str, value| UiAction::SetToolSetting { id: id.into(), value };
    let edit = |action| UiAction::BrushSettings { action };
    let changes = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().changes;
    for (kind, action, id) in [
        ("row", set("spacing", 0.7), "spacing"),
        ("choice", set("blend_mode", 2.), "blend_mode"),
        ("switch", set("anti_aliasing", 0.), "anti_aliasing"),
        ("well", edit(A::SetTipShape { target: TipTarget::Primary, shape: BrushTipShape::Image }), "tip"),
    ] {
        let mut s = open_brush_settings(DefaultBrushPreset::Marker);
        if kind == "row" { edit_brush(&mut s, A::ShowInToolPanel { setting: id.into() }); }
        s.dispatch(action).unwrap();
        assert_eq!(changes(&s), 1, "{kind}");
        edit_brush(&mut s, A::ResetSetting { id: id.into() });
        assert_eq!(changes(&s), 0, "{kind}");
    }
    let mut s = open_brush_settings(DefaultBrushPreset::Marker);
    s.dispatch(set("secondary_color_source", 1.)).unwrap();
    let source = changes(&s);
    let color = layer_core::color::RgbColor::from_linear(layer_core::color::RgbSpace::Srgb, [0.1, 0.4, 0.85, 1.]).unwrap();
    edit_brush(&mut s, A::SetColor { id: "secondary_color".into(), color });
    assert_eq!(changes(&s), source + 1, "color");
    for id in ["size", "flow"] {
        let mut s = open_brush_settings(DefaultBrushPreset::Marker);
        s.dispatch(set(id, 0.5)).unwrap();
        assert_eq!(changes(&s), 0, "{id} is remembered, not changed");
    }
}

#[test]
fn a_saved_second_tip_setting_belongs_to_the_second_tip_page() {
    for id in tool_settings::every_saved_id().into_iter().filter(|id| tool_settings::is_second_tip_setting(id)) {
        assert_eq!(tool_settings::home(id), Some(SettingHome::SecondTip), "{id}");
    }
}
