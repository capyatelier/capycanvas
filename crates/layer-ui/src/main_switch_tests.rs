const MAIN_SWITCHES: [&str; 2] = [tool_settings::SCREEN_SIZE, tool_settings::ANTI_ALIASING];

fn main_page(s: &UiSession<Recorder>) -> Vec<&'static str> {
    shown_ids(s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Main).unwrap())
}

fn panel_switches(s: &UiSession<Recorder>) -> Vec<&'static str> {
    s.state.tool_settings_panel().rows.iter().filter_map(|row| match row {
        ToolPanelRow::Option(crate::ToolOption::Checklist { id, .. } | crate::ToolOption::Choice { id, .. }, _) => MAIN_SWITCHES.into_iter().find(|switch| switch == id),
        _ => None,
    }).collect()
}

fn set_switch(s: &mut UiSession<Recorder>, id: &str, on: bool) {
    s.dispatch(UiAction::SetToolSetting { id: id.into(), value: f32::from(u8::from(on)) }).unwrap();
}

#[test]
fn main_shows_each_switch_on_the_brushes_it_works_on() {
    use layer_core::BrushExecution;
    let mut shown = [0; 2];
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let (page, brush) = (main_page(&s), s.engine.configured_brush());
        let sizes = !matches!(brush.execution, BrushExecution::Watercolor | BrushExecution::Liquify);
        let soft = matches!(preset, DefaultBrushPreset::Airbrush | DefaultBrushPreset::FineDaggerAirbrush);
        let hard = matches!(crate::BrushType::of(brush), Some(crate::BrushType::Ink | crate::BrushType::Stamp)) && !brush.moves_paint_only() && !soft;
        for (index, expected) in [sizes, hard].into_iter().enumerate() {
            assert_eq!(page.contains(&MAIN_SWITCHES[index]), expected, "{preset:?}: {page:?}");
            shown[index] += usize::from(expected);
        }
        let order: Vec<_> = page.iter().filter(|id| matches!(**id, "size" | "flow" | "strength") || MAIN_SWITCHES.contains(id)).copied().collect();
        let strength = page.iter().find(|id| matches!(**id, "flow" | "strength")).copied();
        let expected: Vec<_> = [Some("size"), sizes.then_some("screen_size"), strength, hard.then_some("anti_aliasing")].into_iter().flatten().collect();
        assert_eq!(order, expected, "{preset:?}");
    }
    assert!(shown.iter().all(|&count| count > 10), "{shown:?}");

    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    set_switch(&mut s, "screen_size", true);
    invoke(&mut s, CommandId::NewVectorLayer);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    assert!(!main_page(&s).iter().any(|id| MAIN_SWITCHES.contains(id)), "vector lines have no pixels and no screen size");
    assert!(panel_switches(&s).is_empty());
    assert!(!s.state.tool_settings.iter().any(|setting| setting.numeric.on_screen));
}

#[test]
fn the_tool_panel_gains_a_switch_only_through_the_eye() {
    use crate::BrushSettingsAction::{ResetSetting, ShowInToolPanel};
    use DefaultBrushPreset::*;
    let edge = [GPen, RoughGPen, MaruPen, KaburaPen, Fude, Monoline, Eraser, BlockEraser];
    for preset in DefaultBrushPreset::ALL {
        let mut s = open_brush_settings(preset);
        let start: &[&str] = if edge.contains(&preset) { &["anti_aliasing"] } else { &[] };
        assert_eq!(panel_switches(&s), start, "{preset:?}");
        for id in main_page(&s).into_iter().filter(|id| MAIN_SWITCHES.contains(id)) {
            let on = id == "screen_size";
            set_switch(&mut s, id, on);
            assert_eq!(panel_switches(&s), start, "{preset:?}: changing {id} adds no row");
            assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 1, "{preset:?}: {id} counts once");
            edit_brush(&mut s, ResetSetting { id: id.into() });
            assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0, "{preset:?}: {id}");
        }
    }

    let gpen = GPen as u32;
    let rows = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.iter().filter_map(|row| match row {
        ToolPanelRow::Number(number) => Some(number.setting.id),
        ToolPanelRow::Option(crate::ToolOption::Checklist { id, .. } | crate::ToolOption::Choice { id, .. }, _) => Some(*id),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(rows(&open_brush_settings(Eraser))[..4], ["size", "flow", "anti_aliasing", "hardness"]);
    let mut s = open_brush_settings(GPen);
    edit_brush(&mut s, ShowInToolPanel { setting: "screen_size".into() });
    assert_eq!(rows(&s), ["size", "screen_size", "flow", "smoothing_strength", "anti_aliasing", "taper", "thinnest_line"]);
    edit_brush(&mut s, ShowInToolPanel { setting: "anti_aliasing".into() });
    assert_eq!(panel_switches(&s), ["screen_size"]);

    for saved in [vec![], vec!["hardness".to_owned()]] {
        let mut editing = session(Platform::Gtk).editing_state();
        editing.tools.panel.insert(gpen, saved.clone());
        let mut restored = session(Platform::Gtk);
        restored.restore_editing(EditingState::restore(&serde_json::to_string(&editing).unwrap(), &restored.state.localization)).unwrap();
        restored.select_brush(gpen).unwrap();
        assert!(panel_switches(&restored).is_empty(), "a saved list wins: {saved:?}");
        assert_eq!(restored.tools.panel.get(&gpen), Some(&saved));
    }
}

#[test]
fn a_size_on_screen_shows_the_saved_number_and_a_preview_that_ignores_zoom() {
    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 40. }).unwrap();
    let size = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|setting| setting.id == "size").unwrap().clone();
    let before = size(&s);
    set_switch(&mut s, "screen_size", true);
    let on = size(&s);
    assert!(on.numeric.on_screen && !before.numeric.on_screen);
    assert_eq!((on.value, &on.numeric.unit, on.numeric.max), (40., &before.numeric.unit, before.numeric.max));
    for (zoom, density) in [(0.25, 1.), (1., 2.), (8., 2.)] {
        assert_eq!((on.preview_scale(zoom, density), before.preview_scale(zoom, density)), (1. / density, zoom / density));
    }
    invoke(&mut s, CommandId::Text);
    assert!(!s.state.tool_settings.iter().any(|setting| setting.numeric.on_screen), "only a brush is sized on the screen");
    invoke(&mut s, CommandId::Pen);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    assert_eq!(crate::ToolbarNumericBinding::BrushSize.caption(true), MessageId::BRUSH_SETTINGS_SCREEN_SIZE);

    for query in ["zoom", "size on screen", "screen pixels"] {
        edit_brush(&mut s, crate::BrushSettingsAction::Search { query: query.into() });
        let found: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter().flat_map(shown_ids).collect();
        assert!(found.contains(&"screen_size"), "{query}: {found:?}");
    }
    for query in ["antialiasing", "smooth edges", "pixel", "jagged"] {
        edit_brush(&mut s, crate::BrushSettingsAction::Search { query: query.into() });
        let found: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter().flat_map(shown_ids).collect();
        assert!(found.contains(&"anti_aliasing"), "{query}: {found:?}");
    }
}

#[test]
fn every_edge_level_and_the_screen_size_survive_a_copy_a_reload_undo_a_pack_and_a_backup() {
    use crate::{BrushSettingsAction, BrushType};
    let read = |brush: &layer_core::BrushSnapshot| (brush.options.as_ref().is_some_and(|options| options.screen_size), tool_settings::value(brush, "anti_aliasing").unwrap(), BrushType::of(brush));
    let l = english();
    let brushes = [(DefaultBrushPreset::GPen, BrushType::Ink), (DefaultBrushPreset::Eraser, BrushType::Ink), (DefaultBrushPreset::Spray, BrushType::Stamp)];
    for ((preset, kind), level) in brushes.into_iter().flat_map(|brush| [0., 2., 3.].map(|level| (brush, level))) {
        let want = (true, level, Some(kind));
        let mut s = open_brush_settings(preset);
        set_switch(&mut s, "screen_size", true);
        s.dispatch(UiAction::SetToolSetting { id: "anti_aliasing".into(), value: level }).unwrap();
        assert_eq!(read(s.engine.configured_brush()), want, "{preset:?}");
        edit_brush(&mut s, BrushSettingsAction::Undo);
        assert_eq!(read(s.engine.configured_brush()), (true, 1., Some(kind)), "{preset:?}");
        edit_brush(&mut s, BrushSettingsAction::Redo);
        assert_eq!(read(s.engine.configured_brush()), want, "{preset:?}");

        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &l)).unwrap();
        reopened.select_brush(preset as u32).unwrap();
        assert_eq!(read(reopened.engine.configured_brush()), want, "{preset:?} after a restart");

        let backup = read_again(&s.tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::LibraryBackup, &l).unwrap());
        let mut restored = crate::tools::ToolMemory::default();
        crate::brush_pack::apply_restore_backup(&mut restored, &backup, crate::brush_pack::RestoreBackupMode::Replace, &l).unwrap();
        assert_eq!(read(&restored.brush(preset as u32).unwrap()), want, "{preset:?} from a backup");

        edit_brush(&mut s, BrushSettingsAction::Duplicate);
        let copy = s.state.brush.preset;
        assert!(copy >= tools::OWN_BRUSH_FIRST);
        assert_eq!((read(s.engine.configured_brush()), s.state.brush_settings.as_ref().unwrap().changes), (want, 0), "{preset:?} copy");
        let pack = read_again(&s.tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::Brush { id: copy }, &l).unwrap());
        let shared = layer_core::recipe::compile(&pack.brushes[0].recipe.read("").unwrap(), &|_, picture| Some(picture.into())).unwrap();
        assert_eq!(read(&shared.brush), want, "{preset:?} shared");
        let other = 3. - level;
        s.dispatch(UiAction::SetToolSetting { id: "anti_aliasing".into(), value: other }).unwrap();
        edit_brush(&mut s, BrushSettingsAction::UpdateDefault);
        assert_eq!((read(s.engine.configured_brush()), s.state.brush_settings.as_ref().unwrap().changes), ((true, other, Some(kind)), 0), "{preset:?} new default");
    }
}

fn edge_levels(s: &UiSession<Recorder>) -> Vec<crate::ToolSetItem> {
    let row = s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Main).unwrap().items().into_iter().find_map(|item| match item {
        crate::BrushSettingsItem::Choice(choice) if choice.id() == Some("anti_aliasing") => Some(choice.clone()),
        _ => None,
    }).unwrap();
    let crate::ToolOption::Choice { items, segmented: true, .. } = row.option.clone() else { panic!("{row:?}") };
    items
}

#[test]
fn the_edge_row_offers_only_the_levels_a_brush_can_paint() {
    let build_up = |preset| layer_core::default_brush(preset).rendering.accumulation != layer_core::BrushAccumulation::Uniform;
    let mut dimmed = 0;
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        if !main_page(&s).contains(&"anti_aliasing") { continue; }
        let items = edge_levels(&s);
        assert_eq!(items.iter().map(|item| &*item.label).collect::<Vec<_>>(), ["None", "Weak", "Medium", "Strong"], "{preset:?}");
        assert_eq!(items.iter().map(|item| item.icon).collect::<Vec<_>>(), tool_settings::ANTI_ALIASING_ICONS, "{preset:?}");
        let ink = crate::BrushType::of(s.engine.configured_brush()) == Some(crate::BrushType::Ink);
        let usable = !(ink && build_up(preset));
        assert_eq!(items.iter().map(|item| item.enabled).collect::<Vec<_>>(), [true, true, usable, usable], "{preset:?}");
        assert!(items.iter().all(|item| item.enabled != item.disabled_reason.is_some()), "{preset:?}");
        dimmed += usize::from(!usable);
    }
    assert!(dimmed > 0);

    let gpen = DefaultBrushPreset::GPen as u32;
    for (saved, shown) in [(0., 0), (1., 1), (2., 2), (3., 3), (4., 1), (0.5, 1), (-1., 1)] {
        let mut state = serde_json::to_value(session(Platform::Gtk).editing_state()).unwrap();
        state["tools"]["overrides"] = serde_json::json!({gpen.to_string(): {"anti_aliasing": saved}});
        let mut s = session(Platform::Gtk);
        s.restore_editing(EditingState::restore(&state.to_string(), &english())).unwrap();
        s.select_brush(gpen).unwrap();
        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
        assert_eq!(edge_levels(&s).iter().position(|item| item.selected), Some(shown), "saved {saved}");
    }
}

#[test]
fn an_eraser_keeps_its_type_when_its_anti_aliasing_changes() {
    use crate::{BrushSettingsAction, BrushType};
    let eraser = DefaultBrushPreset::Eraser as u32;
    let kind = |s: &UiSession<Recorder>| BrushType::of(s.engine.configured_brush());
    let mut old = session(Platform::Gtk);
    let mut saved = serde_json::to_value(old.editing_state()).unwrap();
    saved["tools"]["overrides"] = serde_json::json!({eraser.to_string(): {"anti_aliasing": 0.0}});
    old.restore_editing(EditingState::restore(&saved.to_string(), &english())).unwrap();
    old.select_brush(eraser).unwrap();
    assert_eq!((kind(&old), old.engine.configured_brush().rendering.anti_aliasing), (Some(BrushType::Stamp), false), "a brush saved by 1.1.3 paints as it did");

    let mut s = open_brush_settings(DefaultBrushPreset::Eraser);
    set_switch(&mut s, "anti_aliasing", false);
    assert_eq!((kind(&s), s.tools.brush_types.get(&eraser)), (Some(BrushType::Ink), Some(&BrushType::Ink)));
    set_switch(&mut s, "anti_aliasing", true);
    assert_eq!((kind(&s), s.tools.brush_types.get(&eraser)), (Some(BrushType::Ink), None));

    set_switch(&mut s, "screen_size", true);
    set_switch(&mut s, "anti_aliasing", false);
    for brush_type in [BrushType::Stamp, BrushType::Ink] {
        edit_brush(&mut s, BrushSettingsAction::SetType { brush_type });
        assert_eq!(kind(&s), Some(brush_type));
        let brush = s.engine.configured_brush();
        assert!(brush.sizes_on_screen() && !brush.rendering.anti_aliasing, "{brush_type:?} keeps both switches");
        if brush_type == BrushType::Stamp {
            s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.7 }).unwrap();
        }
    }
    edit_brush(&mut s, BrushSettingsAction::SetType { brush_type: BrushType::Stamp });
    edit_brush(&mut s, BrushSettingsAction::ResetSetting { id: "brush_type".into() });
    assert_eq!((kind(&s), s.engine.configured_brush().rendering.anti_aliasing), (Some(BrushType::Ink), false));
}
