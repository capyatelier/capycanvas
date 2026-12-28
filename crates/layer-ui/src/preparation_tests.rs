use super::*;
use test_support::*;

fn preparation_fixture(platform: Platform) -> UiSession<Recorder> {
    let mut s = session(platform);
    s.mutate_session(|m| {
        for panel in &mut m.workspace.layout.panels {
            if let PanelContent::Toolbar { tiles, .. } = &mut panel.content { tiles.clear(); }
        }
        for zone in &mut m.workspace.layout.header.zones { zone.clear(); }
        m.workspace.layout.phone = None;
        m.workspace.layout.phone_grid = None;
    }).unwrap();
    s.changed(regions::LAYOUT, false);
    s
}

fn assert_toolbar(s: &UiSession<Recorder>, presets: &[u32]) {
    let expected: Vec<_> = presets.iter().map(|&id| s.tools.brush_in(id, s.engine.document().composition().color.space).unwrap()).collect();
    let actual = &s.engine.backend().contexts.last().unwrap().brushes;
    assert_eq!(actual.len(), expected.len());
    for brush in &expected { assert!(actual.contains(brush)); }
}

#[test]
fn toolbar_brushes_follow_visible_controls() {
    for platform in Platform::ALL {
        let mut s = preparation_fixture(platform);
        let pencil = Tool::Pencil.default_preset();
        let airbrush = Tool::Airbrush.default_preset();
        let eraser = Tool::Eraser.default_preset();
        let (group, inactive) = s.try_mutate_session(|m| {
            let layout = &mut m.workspace.layout;
            layout.set_panel_visible(Panel::Color, true)?;
            let body_group = layout.panel_group(Panel::Color).unwrap();
            let visible = layout.add_toolbar(Some(body_group), "Visible", &[ToolbarControl::Brush { id: pencil }])?;
            let group = layout.panel_group(visible).unwrap();
            let inactive = layout.add_toolbar(Some(group), "Other tab", &[ToolbarControl::Brush { id: airbrush }])?;
            layout.select_tab(group, visible)?;
            let hidden = layout.add_toolbar(None, "Hidden", &[ToolbarControl::Brush { id: eraser }])?;
            layout.set_panel_visible(hidden, false)?;
            Ok((group, inactive))
        }).unwrap();
        s.changed(regions::LAYOUT, false);
        assert_toolbar(&s, &[pencil]);
        s.try_mutate_session(|m| m.workspace.layout.select_tab(group, inactive)).unwrap();
        s.changed(regions::LAYOUT, false);
        assert_toolbar(&s, &[airbrush]);
        s.try_mutate_session(|m| m.workspace.layout.set_column_collapsed(group, true, [1000., 1000.])).unwrap();
        s.changed(regions::LAYOUT, false);
        assert_toolbar(&s, &[]);
    }
}

#[test]
fn toolbar_commands_remember_brushes_and_overrides_without_camera_rebuilds() {
    let mut s = preparation_fixture(Platform::Gtk);
    let drawing = Tool::Pencil.default_preset();
    let sculpt = Tool::Blend.default_preset();
    s.dispatch(UiAction::SelectBrush { id: drawing }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: sculpt }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: Tool::Eraser.default_preset() }).unwrap();
    s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Remembered", &[
        ToolbarControl::Command { command: CommandId::DrawingBrush },
        ToolbarControl::Command { command: CommandId::Sculpt },
        ToolbarControl::Brush { id: Tool::Eraser.default_preset() },
    ])).unwrap();
    customize(&mut s, CustomizationAction::Header { action: HeaderAction::Add {
        zone: HeaderZone::Left, before: None,
        item: HeaderItem::Tool { control: ToolbarControl::Brush { id: Tool::Airbrush.default_preset() } },
    } });
    s.changed(regions::LAYOUT, false);
    assert_toolbar(&s, &[drawing, sculpt, Tool::Airbrush.default_preset()]);
    let before = s.toolbar_brushes.clone();
    let allocation = s.toolbar_brushes.as_ptr();
    let contexts = s.engine.backend().contexts.len();
    s.state.camera.translation[0] += 10.;
    s.changed(regions::CAMERA, false);
    assert_eq!(s.toolbar_brushes.as_ptr(), allocation);
    assert_eq!(s.toolbar_brushes, before);
    assert_eq!(s.engine.backend().contexts.len(), contexts);
}

#[test]
fn closed_phone_drawer_keeps_the_persistent_brush_bar_visible() {
    for platform in Platform::ALL.into_iter().filter(|p| p.presents_phone_layout()) {
        let mut s = preparation_fixture(platform);
        let pencil = Tool::Pencil.default_preset();
        s.try_mutate_session(|m| {
            m.workspace.layout.insert_phone_tools(
                WorkspacePreset::Painter,
                None,
                &[ToolbarControl::Brush { id: pencil }],
            )?;
            let grid = m.workspace.layout.phone_grid.as_mut().unwrap();
            grid.tiles.retain(|t| {
                matches!(t.kind, crate::PhoneTileKind::Menu | crate::PhoneTileKind::Control(ToolbarControl::Brush { .. }))
            });
            Ok(())
        }).unwrap();
        s.state.phone.platform = Some(platform);
        s.state.phone.hidden = false;
        s.state.customization.drawer = None;
        s.set_viewport([390., 844.], [390, 844]).unwrap();
        s.changed(regions::LAYOUT, false);
        assert!(s.phone_layout().is_some());
        assert_toolbar(&s, &[pencil]);
    }
}

#[test]
fn replacing_the_renderer_resends_one_unchanged_preparation_context() {
    let mut s = preparation_fixture(Platform::Windows);
    s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Brush", &[
        ToolbarControl::Brush { id: Tool::Pencil.default_preset() },
    ])).unwrap();
    s.changed(regions::LAYOUT, false);
    let expected = s.preparation_context.clone().unwrap();
    s.replace_renderer(Recorder::default()).unwrap();
    assert_eq!(s.engine.backend().contexts, vec![expected]);
    s.changed(regions::CAMERA, false);
    assert_eq!(s.engine.backend().contexts.len(), 1);
}

#[test]
fn default_toolbar_warming_matches_presented_tile_and_header_models() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.changed(regions::LAYOUT, false);
        let mut controls = Vec::new();
        if s.phone_layout().is_some() {
            controls.extend(s.state.phone_tools().into_iter().map(|v| v.resolved_control));
        } else {
            for group in s.layout(s.workspace_viewport()).groups {
                controls.extend(s.panel_view(group.active).unwrap().tiles.into_iter().map(|v| v.resolved_control));
            }
            controls.extend(s.header_view().items.into_iter().filter_map(|v| v.resolved_control));
        }
        let mut ids = Vec::new();
        for control in controls {
            let id = match control {
                ToolbarControl::Brush { id } => Some(id),
                ToolbarControl::Command { command } => s.tools.command_preset_in(&s.state.library_faces.resolved, command, &s.state.brush, s.layer_interaction.tool),
                _ => None,
            };
            if let Some(id) = id.filter(|&id| id != s.state.brush.preset && !ids.contains(&id)) { ids.push(id); }
        }
        assert!(!ids.is_empty(), "{platform:?} exposes alternative brushes");
        assert_toolbar(&s, &ids);
    }
}

#[test]
fn customized_slot_warming_follows_the_displayed_variant_and_its_override() {
    let mut s = preparation_fixture(Platform::Gtk);
    let id = Tool::Airbrush.default_preset();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
    invoke(&mut s, CommandId::Eraser);
    let panel = s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Slot", &[ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing }])).unwrap();
    s.changed(regions::LAYOUT, false);
    let tile = s.state.workspace.layout.panel(panel).unwrap().tiles()[0].id;
    s.dispatch(UiAction::ChooseToolVariant { anchor: DrawerAnchor::Tile { panel, tile }, variant: ToolVariant::Command { command: CommandId::Airbrush } }).unwrap();
    invoke(&mut s, CommandId::Eraser);
    let shown = s.panel_view(panel).unwrap().tiles[0].resolved_control;
    assert!(shown == ToolbarControl::Brush { id } || shown == ToolbarControl::Command { command: CommandId::Airbrush });
    assert_toolbar(&s, &[id]);
    let overridden = s.toolbar_brushes.clone();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 91. }).unwrap();
    invoke(&mut s, CommandId::Eraser);
    assert_toolbar(&s, &[id]);
    assert_ne!(s.toolbar_brushes, overridden);
}

#[test]
fn preparation_context_follows_tool_and_selection() {
    use layer_render::{OperationUse, PreparationUses as Uses};
    let mut mismatches = Vec::new();
    for platform in Platform::ALL {
        for (command, expected) in [
            (CommandId::Lasso, Uses {selection_strokes: true, ..Default::default()}),
            (CommandId::RectangleSelect, Uses {selection_strokes: true, ..Default::default()}),
            (CommandId::AutoSelect, Uses {selection_strokes: true, ..Default::default()}),
            (CommandId::ColorSelect, Uses {selection_strokes: true, ..Default::default()}),
            (CommandId::Fill, Uses {fill: true, ..Default::default()}),
            (CommandId::LassoFill, Uses {fill: true, ..Default::default()}),
            (CommandId::EncloseFill, Uses {fill: true, ..Default::default()}),
            (CommandId::SelectionBrush, Uses {selection_strokes: true, selection_paint: true, ..Default::default()}),
            (CommandId::QuickMask, Uses {selection_paint: true, ..Default::default()}),
            (CommandId::PaintUnfilled, Uses {selection_paint: true, fill: true, ..Default::default()}),
            (CommandId::Gradient, Uses {operation: Some(OperationUse::Gradient), ..Default::default()}),
            (CommandId::Figure, Uses {operation: Some(OperationUse::Figure), ..Default::default()}),
            (CommandId::Brush, Uses::default()),
        ] {
            let mut s = session(platform);
            invoke(&mut s, command);
            let actual = s.engine.backend().contexts.last().unwrap().next;
            if actual != expected { mismatches.push(format!("{platform:?}/{command:?}: {actual:?} != {expected:?}")); }
            let count = s.engine.backend().contexts.len();
            s.changed(regions::CAMERA, false);
            assert_eq!(s.engine.backend().contexts.len(), count, "camera changes keep the same next uses");
        }
        let mut s = session(platform);
        invoke(&mut s, CommandId::SelectAll);
        let actual = s.engine.backend().contexts.last().unwrap().next;
        let expected = Uses {transform: true, fill: true, ..Default::default()};
        if actual != expected { mismatches.push(format!("{platform:?}/SelectAll: {actual:?} != {expected:?}")); }
        invoke(&mut s, CommandId::Deselect);
        assert_eq!(s.engine.backend().contexts.last().unwrap().next, Uses::default());
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

#[test]
fn brush_pictures_come_for_the_toolbar_first_then_for_the_open_set_and_then_all_others() {
    let mut s = preparation_fixture(Platform::Web);
    let space = s.engine.document().composition().color.space;
    let library = s.state.library_faces.resolved.clone();
    let picture = |s: &UiSession<Recorder>, id| {
        let style = layer_render::DabStyle::for_brush(&s.tools.brush_in(id, space).unwrap(), layer_core::StrokeTool::Brush);
        layer_core::tip_masks::picture_files().find(|asset| style.tip.primary_asset().is_some_and(|tip| *tip.0 == **asset))
    };
    let mut brushes: Vec<(u32, &str)> = Vec::new();
    for &set in library.all_sets() {
        let found = library.brushes_of(set).iter().find_map(|&id| picture(&s, id).filter(|tip| brushes.iter().all(|(_, seen)| seen != tip)).map(|tip| (id, tip)));
        brushes.extend(found);
    }
    let [(shown, first), (selected, second), ..] = brushes[..] else { panic!("two sets with pictures of their own") };
    s.dispatch(UiAction::SelectBrush { id: selected }).unwrap();
    s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Shown", &[ToolbarControl::Brush { id: shown }])).unwrap();
    s.changed(regions::LAYOUT, false);
    let mut pictures = s.brush_pictures_by_need();
    let at = |asset| pictures.iter().position(|picture| *picture == asset).unwrap();
    assert!(at(first) < at(second) && at(second) < pictures.len() / 2);
    pictures.sort();
    let mut all: Vec<_> = layer_core::tip_masks::picture_files().collect();
    all.sort();
    assert_eq!(pictures, all);
}
