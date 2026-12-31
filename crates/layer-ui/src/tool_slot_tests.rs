fn slot_fixture(platform: Platform, slots: &[ToolSlotId]) -> (UiSession<Recorder>, Panel, Vec<u32>) {
    let controls: Vec<_> = slots.iter().map(|&slot| ToolbarControl::ToolSlot { slot }).collect();
    group_fixture(platform, &controls)
}

fn group_fixture(platform: Platform, controls: &[ToolbarControl]) -> (UiSession<Recorder>, Panel, Vec<u32>) {
    let mut s = session(platform);
    let mut workspace = s.state().workspace.clone();
    let panel = workspace.layout.add_toolbar(None, "Variants", controls).unwrap();
    let ids = workspace.layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
    (s, panel, ids)
}

fn slot_menu(s: &UiSession<Recorder>, anchor: DrawerAnchor) -> Vec<ContextMenuItem> {
    s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap().sections.into_iter().flatten().collect()
}

fn slot_choice(s: &UiSession<Recorder>, anchor: DrawerAnchor, variant: ToolVariant) -> UiAction {
    slot_menu(s, anchor).into_iter().find_map(|item| match item.action {
        Some(action @ UiAction::ChooseToolVariant { variant: value, .. }) if value == variant => Some(action),
        _ => None,
    }).unwrap()
}

fn selected_slot_variant(s: &UiSession<Recorder>, anchor: DrawerAnchor) -> ToolVariant {
    let selected: Vec<_> = slot_menu(s, anchor).into_iter().filter(|item| item.selected == Some(true)).collect();
    assert_eq!(selected.len(), 1);
    let Some(UiAction::ChooseToolVariant { variant, .. }) = selected[0].action.clone() else { panic!("a checked variation is actionable") };
    variant
}

fn activate_slot(s: &mut UiSession<Recorder>, anchor: DrawerAnchor) {
    let action = match anchor {
        DrawerAnchor::Tile { panel, tile } => UiAction::ActivateTile { panel, tile },
        DrawerAnchor::Header { id } => UiAction::ActivateHeaderItem { id },
        _ => panic!("a tool slot belongs to a tile or title-bar item"),
    };
    s.dispatch(action).unwrap();
}

fn add_group_header(s: &mut UiSession<Recorder>, control: ToolbarControl) -> DrawerAnchor {
    customize(s, CustomizationAction::Header { action: HeaderAction::Add {
        zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control },
    } });
    let id = s.state().workspace.layout.header.entries().filter(|entry|
        entry.item == HeaderItem::Tool { control }).last().unwrap().id;
    s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
        id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. },
    }], menu: None }).unwrap();
    DrawerAnchor::Header { id }
}

fn selection_group_commands<'a>(items: impl IntoIterator<Item = &'a ToolSetItem>) -> std::collections::BTreeSet<String> {
    items.into_iter().filter_map(|item| match item.action {
        UiAction::ChooseToolVariant { variant, .. } => Some(variant.command()),
        UiAction::Invoke { command } => Some(command),
        _ => None,
    }).filter(|command| SelectionTool::ALL.iter().any(|tool| tool.command() == *command))
        .map(CommandId::shortcut_id).collect()
}

#[test]
fn tool_group_commands_publish_medium_choices_and_remember_dynamic_icons() {
    for platform in Platform::ALL {
        for (command, groups) in [
            (CommandId::Pencil, &[ToolGroup::Pencil, ToolGroup::Charcoal, ToolGroup::Pastel][..]),
            (CommandId::Pen, &[ToolGroup::Pen, ToolGroup::Ink, ToolGroup::Marker][..]),
            (CommandId::Brush, &[ToolGroup::Watercolor, ToolGroup::Paint, ToolGroup::Oil, ToolGroup::Texture][..]),
        ] {
            let control = ToolbarControl::Command { command };
            assert!(control.has_variants());
            let (mut s, panel, ids) = group_fixture(platform, &[control]);
            let tile = DrawerAnchor::Tile { panel, tile: ids[0] };
            let header = add_group_header(&mut s, control);
            let original_layout = s.state().workspace.layout.clone();
            assert_eq!(slot_menu(&s, tile).len(), groups.len());
            for &group in groups {
                let variant = ToolVariant::BrushGroup { group };
                s.dispatch(slot_choice(&s, tile, variant)).unwrap();
                let remembered = s.state().brush.preset;
                assert_eq!(tools::group(remembered), group);
                for active in [true, false] {
                    if !active { invoke(&mut s, CommandId::Hand); }
                    let tile_view = s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap();
                    assert!(tile_view.has_variants);
                    assert_eq!(tile_view.choice.control, control);
                    assert_eq!(tile_view.choice.icon, group.icon());
                    assert_eq!(tile_view.choice.selected, active);
                    let DrawerAnchor::Header { id } = header else { unreachable!() };
                    let header_view = s.header_view();
                    let header_item = header_view.items.iter().find(|item| item.id == id).unwrap();
                    assert!(header_item.has_variants);
                    assert_eq!(header_item.icon, group.icon());
                    assert_eq!(header_item.selected, active);
                    assert_eq!(selected_slot_variant(&s, tile), variant);
                    assert_eq!(selected_slot_variant(&s, header), variant);
                }
                activate_slot(&mut s, header);
                assert_eq!(s.state().brush.preset, remembered);
                assert!(s.state().customization.drawer.is_none());
                activate_slot(&mut s, header);
                assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, header);
                activate_slot(&mut s, header);
                assert!(s.state().customization.drawer.is_none());
            }
            assert_eq!(s.state().workspace.layout, original_layout, "existing command controls retain their saved identity");
            invoke(&mut s, CommandId::Hand);
            let capture = s.capture_workspace().unwrap();
            let mut restored = session(platform);
            restored.restore_editing(s.editing_state()).unwrap();
            restored.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
            let variant = ToolVariant::BrushGroup { group: *groups.last().unwrap() };
            assert_eq!(selected_slot_variant(&restored, tile), variant);
            assert_eq!(selected_slot_variant(&restored, header), variant);
        }
    }
}

#[test]
fn paint_workspace_brush_button_lists_watercolor_before_paint_and_opens_watercolor() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let mut workspace = s.state().workspace.clone();
        workspace.layout = WorkspacePreset::Illustrator.layout(platform);
        let toolbar = Panel::Toolbar;
        let brush = ToolbarControl::Command { command: CommandId::Brush };
        let tile = workspace.layout.panel(toolbar).unwrap().tiles().iter().find(|tile| tile.control == brush).unwrap().id;
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
        let anchor = DrawerAnchor::Tile { panel: toolbar, tile };
        let groups: Vec<_> = slot_menu(&s, anchor).into_iter().filter_map(|item| match item.action {
            Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushGroup { group }, .. }) => Some(group),
            _ => None,
        }).collect();
        assert_eq!(groups, [ToolGroup::Watercolor, ToolGroup::Paint, ToolGroup::Oil, ToolGroup::Texture], "{platform:?}");
        assert_eq!(selected_slot_variant(&s, anchor), ToolVariant::BrushGroup { group: ToolGroup::Watercolor }, "{platform:?}");
        activate_slot(&mut s, anchor);
        assert_eq!(tools::group(s.state().brush.preset), ToolGroup::Watercolor, "{platform:?}");
    }
}

#[test]
fn tool_group_temporary_brushes_preserve_memory_from_a_nonpainting_tool() {
    for modifier in [false, true] {
        let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[
            ToolbarControl::Command { command: CommandId::Brush },
            ToolbarControl::Command { command: CommandId::DrawingBrush },
        ]);
        let brush = DrawerAnchor::Tile { panel, tile: ids[0] };
        let drawing = DrawerAnchor::Tile { panel, tile: ids[1] };
        let header = add_group_header(&mut s, ToolbarControl::Command { command: CommandId::DrawingBrush });
        let watercolor = ToolVariant::BrushGroup { group: ToolGroup::Watercolor };
        s.dispatch(slot_choice(&s, brush, watercolor)).unwrap();
        invoke(&mut s, CommandId::Hand);
        if modifier {
            let mut settings = s.state().settings.clone();
            let mut holds = settings.hold_keys(Platform::Gtk);
            let hold = holds.iter_mut().find(|hold|
                hold.key == KeyChord::new("alt", Modifiers::default())).unwrap();
            hold.actions.insert(ToolCategory::Navigation, CommandId::Pen.shortcut_id());
            settings.hold_keys = Some(holds);
            s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        }
        let permanent = s.editing_state();
        let name = if modifier { "Alt_L" } else { "p" };
        key(&mut s, name, true, false, false);
        assert!(s.command(CommandId::Pen).selected);
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        let pen = ToolVariant::BrushGroup { group: ToolGroup::Pen };
        assert_eq!(selected_slot_variant(&s, brush), watercolor);
        for anchor in [drawing, header] { assert_eq!(selected_slot_variant(&s, anchor), pen); }
        let tiles = s.panel_view(panel).unwrap().tiles;
        assert_eq!(tiles.iter().find(|tile| tile.id == Some(ids[0])).unwrap().choice.icon, ToolGroup::Watercolor.icon());
        assert_eq!(tiles.iter().find(|tile| tile.id == Some(ids[1])).unwrap().choice.icon, ToolGroup::Pen.icon());
        let DrawerAnchor::Header { id } = header else { unreachable!() };
        assert_eq!(s.header_view().items.iter().find(|item| item.id == id).unwrap().icon, ToolGroup::Pen.icon());
        let during = s.editing_state();
        assert_eq!(during.canvas_tool, permanent.canvas_tool);
        assert_eq!(during.preset, permanent.preset);
        assert_eq!(during.tools, permanent.tools);
        key(&mut s, name, false, false, false);
        let queued = s.editing_state();
        assert_eq!(queued.canvas_tool, permanent.canvas_tool);
        assert_eq!(queued.preset, permanent.preset);
        assert_eq!(queued.tools, permanent.tools);
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        s.frame(3, 3).unwrap();
        assert!(s.command(CommandId::Hand).selected);
        assert_eq!(s.state().brush.preset, permanent.preset);
        assert_eq!(s.editing_state().tools, permanent.tools);
        for anchor in [brush, drawing, header] {
            assert_eq!(selected_slot_variant(&s, anchor), watercolor);
        }
        if !modifier {
            key(&mut s, "p", true, false, false);
            let released = key(&mut s, "p", false, false, false);
            assert_eq!(released.change.regions & (regions::BRUSH | regions::COMMANDS), regions::BRUSH | regions::COMMANDS);
            assert!(s.command(CommandId::Pen).selected);
            assert_eq!(selected_slot_variant(&s, drawing), pen);
            assert_eq!(selected_slot_variant(&s, header), pen);
            assert_eq!(selected_slot_variant(&s, brush), watercolor);
            assert_eq!(s.header_view().items.iter().find(|item| item.id == id).unwrap().icon, ToolGroup::Pen.icon());
        } else {
            key(&mut s, "Alt_L", true, false, false);
            assert!(s.command(CommandId::Pen).selected);
            invoke(&mut s, CommandId::Eraser);
            assert!(s.command(CommandId::Eraser).selected);
            assert_eq!(s.editing_state().tools.drawing(), permanent.tools.drawing());
            assert_eq!(selected_slot_variant(&s, drawing), watercolor);
            assert_eq!(selected_slot_variant(&s, header), watercolor);
            key(&mut s, "Alt_L", false, false, false);
            assert!(s.command(CommandId::Eraser).selected);
        }
    }
}

#[test]
fn blend_offers_its_sets_and_keeps_its_own_icon() {
    assert!((ToolVariant::Command { command: CommandId::Blend }).opens_set());
    let control = ToolbarControl::Command { command: CommandId::Blend };
    let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
    let tile = DrawerAnchor::Tile { panel, tile: ids[0] };
    assert_eq!(slot_menu(&s, tile).len(), 3);
    for group in [ToolGroup::Blend, ToolGroup::WetPaint, ToolGroup::Effects] {
        s.dispatch(slot_choice(&s, tile, ToolVariant::BrushGroup { group })).unwrap();
        assert_eq!((tools::group(s.state().brush.preset), s.state().brush.tool), (group, Tool::Blend));
        let tile_view = s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap();
        assert_eq!(tile_view.choice.icon, "blend");
    }
}

#[test]
fn paint_groups_keep_all_blenders_at_their_origin() {
    let mut s = session(Platform::Gtk);
    let layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let tiles = layout.panel(Panel::Toolbar).unwrap().tiles().to_vec();
    let tile = tiles.iter().find(|tile| tile.control == ToolbarControl::ToolSlot { slot: ToolSlotId::Blend }).unwrap().id;
    let anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile };
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout, ..WorkspaceState::default() }) }).unwrap();
    let groups = [(ToolGroup::Blend, 11), (ToolGroup::WetPaint, 6), (ToolGroup::Effects, 7)];
    let variants = groups.map(|(group, _)| ToolVariant::BrushGroup { group });
    assert_eq!(slot_menu(&s, anchor).into_iter().map(|item| item.action.unwrap()).collect::<Vec<_>>(),
        variants.map(|variant| UiAction::ChooseToolVariant { anchor, variant }));
    for (group, count) in groups {
        let variant = ToolVariant::BrushGroup { group };
        s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
        activate_slot(&mut s, anchor);
        let presets: Vec<_> = tools::group_presets(group).collect();
        assert_eq!(presets.len(), count);
        for id in presets {
            let view = s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap();
            assert_eq!(view.groups.iter().map(|item| item.label.to_string()).collect::<Vec<_>>(),
                variants.map(|variant| variant.label(s.localization())));
            assert!(view.subtools.iter().all(|item| matches!(item.action, UiAction::SelectBrush { .. })));
            let action = view.subtools.iter().find(|item| item.preview == Some(id)).unwrap().action.clone();
            s.dispatch(action).unwrap();
            assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, anchor);
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            let choice = &s.panel_view(Panel::Toolbar).unwrap().tiles.into_iter().find(|item| item.id == Some(tile)).unwrap().choice;
            assert!(choice.selected);
            assert_eq!(choice.icon, tools::icon(id));
        }
        activate_slot(&mut s, anchor);
        let remembered = s.state().brush.preset;
        invoke(&mut s, CommandId::Pen);
        let choice = &s.panel_view(Panel::Toolbar).unwrap().tiles.into_iter().find(|item| item.id == Some(tile)).unwrap().choice;
        assert!(!choice.selected);
        assert_eq!(choice.icon, tools::icon(remembered));
        assert_eq!(selected_slot_variant(&s, anchor), variant);
        activate_slot(&mut s, anchor);
        assert_eq!(s.state().brush.preset, remembered);
    }
    assert_eq!(s.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles(), tiles);
    assert!(ToolSlotId::AutomaticSelection.variants().contains(&ToolVariant::Command { command: CommandId::TonalSelect }));
    assert!(ToolSlotId::Operation.variants().contains(&ToolVariant::Command { command: CommandId::Crop }));
    let editing = s.editing_state();
    editing.validate().unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(editing).unwrap();
    restored.adopt_workspace(PreparedWorkspace::new(s.capture_workspace().unwrap()).unwrap()).unwrap();
    assert_eq!(selected_slot_variant(&restored, anchor), ToolVariant::BrushGroup { group: ToolGroup::Effects });
    assert_eq!(restored.state().brush.preset, DefaultBrushPreset::DitherBlender as u32);
}

#[test]
fn tool_group_presets_leave_pinned_brushes_as_leaf_controls() {
    for command in [CommandId::Airbrush, CommandId::Liquify, CommandId::Eraser] {
        assert!((ToolVariant::Command { command }).opens_set());
        let control = ToolbarControl::Command { command };
        assert!(control.has_variants());
        let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let menu = slot_menu(&s, anchor);
        let count = match command { CommandId::Airbrush => 10, _ => tools::brush_ids().filter(|&id| tools::tool(id).command() == command).count() };
        assert_eq!(menu.len(), count);
        for item in menu {
            let Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushPreset { id }, .. }) = item.action else { panic!("single-medium groups publish brush presets") };
            assert_eq!(tools::tool(id).command(), command);
            assert!(!(ToolVariant::BrushPreset { id }).opens_set());
            s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::BrushPreset { id } }).unwrap();
            assert_eq!(s.state().brush.preset, id);
            assert_eq!(selected_slot_variant(&s, anchor), ToolVariant::BrushPreset { id });
            assert!(s.state().tool_set.groups.is_empty());
        }
    }
    for control in [ToolbarControl::Brush { id: Tool::Pen.default_preset() }, ToolbarControl::Command { command: CommandId::Clone }, ToolbarControl::Command { command: CommandId::Heal }, ToolbarControl::Command { command: CommandId::SpotHeal }, ToolbarControl::Command { command: CommandId::Eyedropper }, ToolbarControl::Command { command: CommandId::Zoom }] {
        assert!(!control.has_variants());
        let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let header = add_group_header(&mut s, control);
        assert!(!s.panel_view(panel).unwrap().tiles.iter().find(|item| item.id == Some(ids[0])).unwrap().has_variants);
        let DrawerAnchor::Header { id } = header else { unreachable!() };
        assert!(!s.header_view().items.iter().find(|item| item.id == id).unwrap().has_variants);
        assert!(s.context_menu(ContextTarget::ToolVariants { anchor }).is_err());
        assert!(s.context_menu(ContextTarget::ToolVariants { anchor: header }).is_err());
    }
    for command in [CommandId::Hand, CommandId::RotateView] {
        assert!(!(ToolVariant::Command { command }).opens_set());
        let control = ToolbarControl::Command { command };
        assert!(control.has_variants());
        let (s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
        let menu = slot_menu(&s, DrawerAnchor::Tile { panel, tile: ids[0] });
        let commands: Vec<_> = menu.iter().filter_map(|item| match item.action {
            Some(UiAction::ChooseToolVariant { variant: ToolVariant::Command { command }, .. }) => Some(command),
            _ => None,
        }).collect();
        assert_eq!(commands, [CommandId::Hand, CommandId::RotateView]);
    }
}

#[test]
fn single_leaf_tools_open_settings_without_duplicate_variations() {
    for platform in Platform::ALL {
        for command in [CommandId::Clone, CommandId::Heal, CommandId::SpotHeal] {
            assert!(!(ToolVariant::Command { command }).opens_set());
            let control = ToolbarControl::Command { command };
            let (mut s, panel, ids) = group_fixture(platform, &[control]);
            let tile = DrawerAnchor::Tile { panel, tile: ids[0] };
            let header = add_group_header(&mut s, control);
            for anchor in [tile, header] {
                invoke(&mut s, CommandId::Hand);
                activate_slot(&mut s, anchor);
                assert!(s.command(command).selected);
                activate_slot(&mut s, anchor);
                let drawer = s.state().customization.drawer.as_ref().unwrap();
                assert_eq!(drawer.anchor, anchor);
                assert_eq!(drawer.columns, [vec![Panel::ToolSettings]]);
                assert!(s.state().tool_set.groups.is_empty());
                assert!(s.state().tool_set.subtools.is_empty());
                activate_slot(&mut s, anchor);
                assert!(s.state().customization.drawer.is_none());
            }
        }
    }
}

#[test]
fn paint_retouch_slot_keeps_leaf_icons_memory_and_restored_selection() {
    for platform in Platform::ALL {
        let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Retouch]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let presets = [DefaultBrushPreset::CloneStamp, DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush];
        for preset in presets {
            let id = preset as u32;
            let variant = ToolVariant::BrushPreset { id };
            s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
            activate_slot(&mut s, anchor);
            assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, anchor);
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            let choices = s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap();
            assert_eq!(choices.groups.iter().chain(&choices.subtools).filter(|item|
                matches!(item.action, UiAction::ChooseToolVariant { .. })).count(), 3);
            assert!(!choices.groups.iter().chain(&choices.subtools).any(|item|
                matches!(item.action, UiAction::SelectBrush { .. } | UiAction::SelectToolGroup { .. })));
            activate_slot(&mut s, anchor);
            invoke(&mut s, CommandId::Hand);
            let choice = &s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap().choice;
            assert_eq!(choice.icon, tools::icon(id));
            assert!(!choice.selected);
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            activate_slot(&mut s, anchor);
            assert_eq!(s.state().brush.preset, id);
        }
        let mut restored = session(platform);
        restored.restore_editing(s.editing_state()).unwrap();
        restored.adopt_workspace(PreparedWorkspace::new(s.capture_workspace().unwrap()).unwrap()).unwrap();
        assert_eq!(selected_slot_variant(&restored, anchor), ToolVariant::BrushPreset { id: DefaultBrushPreset::SpotHealingBrush as u32 });
    }
}

#[test]
fn tool_group_sketch_markers_memory_and_drawer_origins() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(platform), ..WorkspaceState::default()
        }) }).unwrap();
        let original_layout = crate::durable_layout(&s.state().workspace.layout);
        for (command, variant) in [
            (CommandId::DrawingBrush, ToolVariant::BrushGroup { group: ToolGroup::Pen }),
            (CommandId::Sculpt, ToolVariant::BrushGroup { group: ToolGroup::Liquify }),
            (CommandId::Select, ToolVariant::Command { command: CommandId::PolygonSelect }),
        ] {
            let control = ToolbarControl::Command { command };
            assert!(control.has_variants());
            let (panel, id) = s.state().workspace.layout.panels.iter().find_map(|panel|
                panel.tiles().iter().find(|tile| tile.control == control).map(|tile| (panel.id, tile.id))).unwrap();
            let header = s.state().workspace.layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control }).map(|entry| DrawerAnchor::Header { id: entry.id });
            let anchor = header.unwrap_or(DrawerAnchor::Tile { panel, tile: id });
            if let Some(DrawerAnchor::Header { id }) = header {
                s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
                    id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. },
                }], menu: None }).unwrap();
            }
            assert!(s.panel_view(panel).unwrap().tiles.iter().find(|tile| tile.id == Some(id)).unwrap().has_variants);
            if let Some(DrawerAnchor::Header { id }) = header {
                assert!(s.header_view().items.iter().find(|item| item.id == id).unwrap().has_variants);
            }
            s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            let expected_icon = match variant { ToolVariant::BrushGroup { group } => group.icon(), _ => variant.command().icon().unwrap() };
            if let Some(DrawerAnchor::Header { id }) = header {
                let view = s.header_view();
                let item = view.items.iter().find(|item| item.id == id).unwrap();
                assert!(item.selected);
                assert_eq!(item.icon, expected_icon);
                assert_eq!(selected_slot_variant(&s, header.unwrap()), variant);
            }
            invoke(&mut s, CommandId::Hand);
            assert_eq!(s.panel_view(panel).unwrap().tiles.iter().find(|tile| tile.id == Some(id)).unwrap().choice.icon, expected_icon);
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            if let Some(DrawerAnchor::Header { id }) = header {
                let view = s.header_view();
                let item = view.items.iter().find(|item| item.id == id).unwrap();
                assert!(!item.selected);
                assert_eq!(item.icon, expected_icon);
                assert_eq!(selected_slot_variant(&s, header.unwrap()), variant);
            }
            activate_slot(&mut s, anchor);
            assert!(s.state().customization.drawer.is_none());
            activate_slot(&mut s, anchor);
            let drawer = s.state().customization.drawer.as_ref().unwrap();
            assert_eq!(drawer.anchor, anchor);
            if matches!(command, CommandId::DrawingBrush | CommandId::Sculpt) {
                assert!(drawer.is_brush());
                let lib = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap();
                let sibling = lib.sets.iter().find(|set| !set.selected).unwrap().key;
                s.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::SelectSet { set: sibling } }).unwrap();
            } else {
                let choices = drawer.tool_set.as_ref().unwrap_or_else(|| s.state().tool_panel(Panel::Tools));
                let sibling = choices.groups.iter().chain(&choices.subtools).find(|item| !item.selected).unwrap().action.clone();
                s.dispatch(sibling).unwrap();
            }
            assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, anchor);
            activate_slot(&mut s, anchor);
            assert!(s.state().customization.drawer.is_none());
        }
        assert_eq!(crate::durable_layout(&s.state().workspace.layout), original_layout);
    }
}

#[test]
fn tool_group_selection_scopes_agree_without_overlap() {
    let manual = [CommandId::Lasso, CommandId::RectangleSelect, CommandId::EllipseSelect, CommandId::PolygonSelect, CommandId::SelectionBrush];
    let automatic = [CommandId::AutoSelect, CommandId::ColorSelect, CommandId::TonalSelect];
    assert!(!manual.iter().any(|command| automatic.contains(command)));
    for (control, commands) in [
        (ToolbarControl::ToolSlot { slot: ToolSlotId::ManualSelection }, &manual[..]),
        (ToolbarControl::ToolSlot { slot: ToolSlotId::AutomaticSelection }, &automatic[..]),
        (ToolbarControl::ToolSlot { slot: ToolSlotId::Marquee }, &[CommandId::RectangleSelect, CommandId::EllipseSelect][..]),
        (ToolbarControl::ToolSlot { slot: ToolSlotId::Lasso }, &[CommandId::Lasso, CommandId::PolygonSelect][..]),
        (ToolbarControl::Command { command: CommandId::Select }, &SelectionTool::ALL.map(SelectionTool::command)[..]),
    ] {
        let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let expected: std::collections::BTreeSet<_> = commands.iter().map(|command| command.shortcut_id()).collect();
        let menu = slot_menu(&s, anchor);
        assert_eq!(menu.len(), commands.len());
        assert_eq!(menu.iter().map(|item| match item.action {
            Some(UiAction::ChooseToolVariant { variant, .. }) => variant.command().shortcut_id(),
            _ => panic!("selection siblings are anchored choices"),
        }).collect::<std::collections::BTreeSet<_>>(), expected);
        for &command in commands {
            s.dispatch(slot_choice(&s, anchor, ToolVariant::Command { command })).unwrap();
            let docked = s.state().tool_panel(Panel::Tools);
            assert!(docked.groups.is_empty());
            assert_eq!(selection_group_commands(docked.groups.iter().chain(&docked.subtools)), expected);
            activate_slot(&mut s, anchor);
            let drawer = s.state().customization.drawer.as_ref().unwrap();
            assert_eq!(drawer.anchor, anchor);
            let view = drawer.tool_set.as_ref().unwrap_or_else(|| s.state().tool_panel(Panel::Tools));
            assert!(view.groups.is_empty());
            assert_eq!(selection_group_commands(view.groups.iter().chain(&view.subtools)), expected);
            assert_eq!(view.groups.iter().chain(&view.subtools).filter(|item| item.selected).count(), 1);
            activate_slot(&mut s, anchor);
            assert!(s.state().customization.drawer.is_none());
        }
    }
}

#[test]
fn tool_group_existing_nonpaint_commands_keep_layout_identity() {
    for (command, slot) in [
        (CommandId::Figure, ToolSlotId::Figure), (CommandId::Ruler, ToolSlotId::Ruler),
        (CommandId::Gradient, ToolSlotId::Gradient), (CommandId::Move, ToolSlotId::Operation),
        (CommandId::Fill, ToolSlotId::Fill),
        (CommandId::LassoFill, ToolSlotId::Fill),
    ] {
        let control = ToolbarControl::Command { command };
        assert!(control.has_variants());
        let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[control]);
        if command == CommandId::Move {
            s.fill_selection(rectangle([100., 100., 300., 300.])).unwrap();
            s.frame(1, 1).unwrap();
        }
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let header = add_group_header(&mut s, control);
        let layout = s.state().workspace.layout.clone();
        assert_eq!(slot_menu(&s, anchor).len(), slot.variants().len());
        for &variant in slot.variants() {
            s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
            crate::session::test_support::finish_fixture_content_bounds(&mut s);
            let view = s.panel_view(panel).unwrap();
            let tile = view.tiles.iter().find(|tile| tile.id == Some(ids[0])).unwrap();
            assert!(tile.has_variants && tile.choice.selected);
            assert_eq!(tile.choice.control, control);
            assert_eq!(tile.choice.icon, variant.icon());
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            assert_eq!(selected_slot_variant(&s, header), variant);
            if s.command(CommandId::CancelTransform).enabled { invoke(&mut s, CommandId::CancelTransform); }
            invoke(&mut s, CommandId::Hand);
            let view = s.panel_view(panel).unwrap();
            let tile = view.tiles.iter().find(|tile| tile.id == Some(ids[0])).unwrap();
            assert!(!tile.choice.selected);
            assert_eq!(tile.choice.icon, variant.icon());
            assert_eq!(selected_slot_variant(&s, anchor), variant);
            assert_eq!(selected_slot_variant(&s, header), variant);
        }
        assert_eq!(s.state().workspace.layout, layout);
        let capture = s.capture_workspace().unwrap();
        let mut restored = session(Platform::Gtk);
        restored.restore_editing(s.editing_state()).unwrap();
        restored.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        assert_eq!(selected_slot_variant(&restored, anchor), *slot.variants().last().unwrap());
        assert_eq!(selected_slot_variant(&restored, header), *slot.variants().last().unwrap());
    }
}

#[test]
fn queued_header_measurements_cannot_overwrite_a_replaced_header() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        let mut s = session(platform);
        let old_items: Vec<_> = s.state().workspace.layout.header.entries().enumerate().map(|(index, entry)|
            HeaderItemBounds { id: entry.id, bounds: Bounds { x: index as f32 * 50., y: 0., width: 50., height: 60. } }).collect();
        assert!(old_items.len() > 1);
        let mut workspace = s.state().workspace.clone();
        let entry = workspace.layout.header.entries().next().unwrap().clone();
        workspace.layout.header.zones = [vec![entry], Vec::new(), Vec::new()];
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
        let current_items = vec![HeaderItemBounds { id: old_items[0].id,
            bounds: Bounds { x: 20., y: 0., width: 40., height: 48. } }];
        s.dispatch(UiAction::MeasureHeader { height: 48., items: current_items, menu: None }).unwrap();
        let current = s.state().workspace.layout.header_presentation.clone();
        let revision = s.state().revision;
        let stale = UiAction::MeasureHeader { height: 60., items: old_items.clone(), menu: None };
        let change = s.dispatch(stale.clone()).unwrap();
        assert_eq!(change.regions, 0);
        assert_eq!(s.state().revision, revision);
        assert_eq!(s.state().workspace.layout.header_presentation, current);
        let mut malformed = old_items.clone();
        malformed[0].bounds.x = -1.;
        assert!(s.dispatch(UiAction::MeasureHeader { height: 60., items: malformed, menu: None }).is_err());
        assert!(s.dispatch(UiAction::MeasureHeader { height: f32::NAN, items: old_items.clone(), menu: None }).is_err());
        assert!(s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![old_items[0], old_items[0]], menu: None }).is_err());
        assert_eq!(s.state().workspace.layout.header_presentation, current);
    }
}

#[test]
fn shipped_tool_slot_presets_keep_compact_counts_and_separate_pen_and_pencil() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
        for (preset, count) in [(WorkspacePreset::Illustrator, 19), (WorkspacePreset::Photographer, 17)] {
            let layout = preset.layout(platform);
            let controls: Vec<_> = layout.panel(Panel::Toolbar).unwrap().tiles().iter().map(|tile| tile.control).collect();
            assert_eq!(controls.iter().filter(|control| !matches!(control, ToolbarControl::Color | ToolbarControl::Divider)).count(), count);
            if preset == WorkspacePreset::Illustrator {
                for command in [CommandId::Pen, CommandId::Pencil] {
                    assert!(controls.contains(&ToolbarControl::Command { command }));
                }
            }
            layout.validate().unwrap();
        }
        let sketch = WorkspacePreset::Painter.layout(platform);
        assert!(!sketch.panels.iter().flat_map(|panel| panel.tiles()).any(|tile|
            matches!(tile.control, ToolbarControl::ToolSlot { .. })));
        assert_eq!(sketch.header.entries().filter_map(|entry|
            if let HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot } } = entry.item { Some(slot) } else { None }).collect::<Vec<_>>(), [ToolSlotId::Fill]);
    }
}

#[test]
fn shipped_paint_order_keeps_remembered_groups_in_their_slots() {
    use CommandId as C;
    use ToolSlotId as S;
    use ToolbarControl::{Command, ToolSlot, Divider, Color};
    let expected = [
        Command { command: C::Pen }, Command { command: C::Pencil }, Command { command: C::Brush }, Command { command: C::Eraser },
        Command { command: C::Airbrush }, ToolSlot { slot: S::Blend }, Command { command: C::Liquify }, ToolSlot { slot: S::Retouch }, Divider,
        ToolSlot { slot: S::ManualSelection }, ToolSlot { slot: S::AutomaticSelection }, ToolSlot { slot: S::Fill }, ToolSlot { slot: S::Gradient }, Divider,
        ToolSlot { slot: S::Operation }, ToolSlot { slot: S::Figure }, ToolSlot { slot: S::Text }, ToolSlot { slot: S::Ruler },
        Command { command: C::Hand }, Command { command: C::Zoom }, Command { command: C::Eyedropper }, Color,
    ];
    for platform in Platform::ALL {
        let layout = WorkspacePreset::Illustrator.layout(platform);
        let tiles = layout.panel(Panel::Toolbar).unwrap().tiles().to_vec();
        assert_eq!(tiles.iter().map(|tile| tile.control).collect::<Vec<_>>(), expected, "{platform:?}");
        let mut s = session(platform);
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout, ..WorkspaceState::default() }) }).unwrap();
        let remembered = [
            (S::AutomaticSelection, ToolVariant::Command { command: C::TonalSelect }),
            (S::Blend, ToolVariant::BrushGroup { group: ToolGroup::Effects }),
            (S::Retouch, ToolVariant::BrushPreset { id: DefaultBrushPreset::SpotHealingBrush as u32 }),
        ];
        for (slot, variant) in remembered {
            let tile = tiles.iter().find(|tile| tile.control == ToolSlot { slot }).unwrap().id;
            let anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile };
            s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
        }
        invoke(&mut s, C::Hand);
        let mut restored = session(platform);
        restored.restore_editing(s.editing_state()).unwrap();
        restored.adopt_workspace(PreparedWorkspace::new(s.capture_workspace().unwrap()).unwrap()).unwrap();
        for (slot, variant) in remembered {
            let tile = tiles.iter().find(|tile| tile.control == ToolSlot { slot }).unwrap().id;
            let anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile };
            assert_eq!(selected_slot_variant(&restored, anchor), variant, "{platform:?} {slot:?}");
            activate_slot(&mut restored, anchor);
            assert_eq!(selected_slot_variant(&restored, anchor), variant);
            assert!(restored.command(variant.command()).selected);
            invoke(&mut restored, C::Hand);
        }
        assert_eq!(restored.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles(), tiles);
    }
}

#[test]
fn slot_menus_publish_only_member_choices_and_activate_their_leaf_tools() {
    let slots = [ToolSlotId::Drawing, ToolSlotId::Marquee, ToolSlotId::Lasso,
        ToolSlotId::AutomaticSelection, ToolSlotId::ManualSelection, ToolSlotId::Healing,
        ToolSlotId::PhotoFill, ToolSlotId::Fill, ToolSlotId::Blend, ToolSlotId::Retouch, ToolSlotId::Operation,
        ToolSlotId::Figure, ToolSlotId::Text, ToolSlotId::Ruler, ToolSlotId::Gradient, ToolSlotId::Paint, ToolSlotId::PhotoRetouch, ToolSlotId::Bucket];
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
        let (mut s, panel, ids) = slot_fixture(platform, &slots);
        for (slot, tile) in slots.into_iter().zip(ids) {
            let anchor = DrawerAnchor::Tile { panel, tile };
            let menu = slot_menu(&s, anchor);
            assert_eq!(menu.len(), slot.variants().len(), "{platform:?} {slot:?}");
            for (item, variant) in menu.iter().zip(slot.variants()) {
                assert!(item.sections.is_empty());
                assert!(!item.label.is_empty());
                assert_eq!(item.action, Some(UiAction::ChooseToolVariant { anchor, variant: *variant }));
                assert!(item.selected.is_some());
            }
            for variant in slot.variants() {
                let item = slot_menu(&s, anchor).into_iter().find(|item|
                    item.action == Some(UiAction::ChooseToolVariant { anchor, variant: *variant })).unwrap();
                if item.enabled {
                    s.dispatch(item.action.unwrap()).unwrap();
                    crate::session::test_support::finish_fixture_content_bounds(&mut s);
                    if let ToolVariant::BrushGroup { group } = variant {
                        assert_eq!(tools::group(s.state().brush.preset), *group);
                    } else if variant.command() == CommandId::ScaleRotate {
                        assert_eq!(s.state().layer_tools.tool, LayerCanvasTool::Transform);
                    } else {
                        assert!(s.command(variant.command()).selected, "{platform:?} {slot:?} {variant:?}");
                    }
                    assert_eq!(selected_slot_variant(&s, anchor), *variant);
                    if s.command(CommandId::CancelTransform).enabled { invoke(&mut s, CommandId::CancelTransform); }
                }
            }
            let view = s.panel_view(panel).unwrap();
            let item = view.tiles.iter().find(|item| item.id == Some(tile)).unwrap();
            assert!(item.has_variants);
            assert_eq!(item.choice.control, ToolbarControl::ToolSlot { slot });
        }
    }
}

#[test]
fn phone_tile_groups_start_on_spot_healing_transform_paint_and_fill() {
    let slots = [ToolSlotId::PhotoRetouch, ToolSlotId::Operation, ToolSlotId::Paint, ToolSlotId::Bucket];
    let (mut s, panel, ids) = slot_fixture(Platform::Android, &slots);
    let anchors: Vec<_> = ids.into_iter().map(|tile| DrawerAnchor::Tile { panel, tile }).collect();
    let command = |command| ToolVariant::Command { command };
    assert_eq!(anchors.iter().map(|&anchor| selected_slot_variant(&s, anchor)).collect::<Vec<_>>(),
        [ToolVariant::BrushGroup { group: ToolGroup::Retouch }, command(CommandId::ScaleRotate), ToolVariant::BrushGroup { group: ToolGroup::Paint }, command(CommandId::Fill)]);
    activate_slot(&mut s, anchors[0]);
    assert!(s.command(CommandId::SpotHeal).selected);
    activate_slot(&mut s, anchors[2]);
    assert_eq!(tools::group(s.state().brush.preset), ToolGroup::Paint);
    activate_slot(&mut s, anchors[3]);
    assert!(s.command(CommandId::Fill).selected);
}

#[test]
fn choosing_a_variant_selects_once_and_active_slot_clicks_keep_settings_drawers() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
        let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Drawing, ToolSlotId::Gradient]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
        s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
        assert!(s.command(CommandId::Airbrush).selected);
        assert!(s.state().customization.drawer.is_none());
        let chosen = s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap();
        assert!(chosen.choice.selected);
        assert_eq!(chosen.choice.icon, s.command(CommandId::Airbrush).icon.unwrap());
        invoke(&mut s, CommandId::Eraser);
        activate_slot(&mut s, anchor);
        assert!(s.command(CommandId::Airbrush).selected);
        assert!(s.state().customization.drawer.is_none());
        activate_slot(&mut s, anchor);
        let drawer = s.state().customization.drawer.as_ref().unwrap();
        assert_eq!(drawer.anchor, anchor);
        assert!(drawer.columns.iter().flatten().any(|panel| *panel == Panel::ToolSettings));
        let pencil = ToolVariant::Command { command: CommandId::Pencil };
        s.dispatch(slot_choice(&s, anchor, pencil)).unwrap();
        assert_eq!(selected_slot_variant(&s, anchor), pencil);
        assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, anchor);
        activate_slot(&mut s, anchor);
        assert!(s.state().customization.drawer.is_none());
    }
}

#[test]
fn grouped_slots_publish_the_same_siblings_in_menus_panels_and_drawers() {
    for slot in ToolSlotId::ALL {
        let sets = matches!(slot, ToolSlotId::Drawing | ToolSlotId::Blend | ToolSlotId::Figure | ToolSlotId::Paint | ToolSlotId::PhotoRetouch);
        let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[slot]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        if slot == ToolSlotId::Operation {
            s.fill_selection(rectangle([100., 100., 300., 300.])).unwrap();
            s.frame(1, 1).unwrap();
        }
        for &variant in slot.variants() {
            assert_eq!(variant.opens_set(), sets, "{slot:?}/{variant:?}");
            s.dispatch(slot_choice(&s, anchor, variant)).unwrap();
            crate::session::test_support::finish_fixture_content_bounds(&mut s);
            let menu = slot_menu(&s, anchor);
            let docked = &s.state().tool_set;
            assert_eq!(docked.groups.is_empty(), !sets, "{slot:?}/{variant:?}");
            let siblings: Vec<_> = docked.groups.iter().chain(&docked.subtools)
                .filter(|item| matches!(item.action, UiAction::ChooseToolVariant { anchor: origin, .. } if origin == anchor)).collect();
            assert_eq!(siblings.iter().map(|item| item.label.as_ref()).collect::<Vec<_>>(),
                menu.iter().map(|item| item.label.as_str()).collect::<Vec<_>>(), "{slot:?}");
            assert_eq!(siblings.iter().map(|item| item.enabled).collect::<Vec<_>>(),
                menu.iter().map(|item| item.enabled).collect::<Vec<_>>(), "{slot:?}");
            activate_slot(&mut s, anchor);
            let drawer = s.state().customization.drawer.as_ref().unwrap();
            assert_eq!(drawer.columns, [vec![if matches!(slot, ToolSlotId::Fill | ToolSlotId::Bucket) { Panel::Tools } else { Panel::Brushes }], vec![Panel::ToolSettings]]);
            let choices = drawer.tool_set.as_ref().unwrap();
            assert_eq!(choices.groups.is_empty(), !sets, "{slot:?}/{variant:?}");
            let drawer_siblings: Vec<_> = choices.groups.iter().chain(&choices.subtools)
                .filter(|item| matches!(item.action, UiAction::ChooseToolVariant { anchor: origin, .. } if origin == anchor)).collect();
            assert_eq!(drawer_siblings.iter().map(|item| &item.action).collect::<Vec<_>>(),
                slot.variants().iter().map(|&variant| UiAction::ChooseToolVariant { anchor, variant }).collect::<Vec<_>>().iter().collect::<Vec<_>>());
            assert_eq!(drawer_siblings.iter().filter(|item| item.selected).count(), 1);
            activate_slot(&mut s, anchor);
            if s.command(CommandId::CancelTransform).enabled { invoke(&mut s, CommandId::CancelTransform); }
        }
    }
}

#[test]
fn title_bar_slots_use_the_same_choices_and_resolved_presentation() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
        let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Drawing]);
        customize(&mut s, CustomizationAction::Header { action: HeaderAction::Add {
            zone: HeaderZone::Left, before: None,
            item: HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing } },
        } });
        let id = s.state().workspace.layout.header.entries().find(|entry|
            entry.item == HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing } }).unwrap().id;
        let anchor = DrawerAnchor::Header { id };
        let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
        let tile_anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        assert_eq!(slot_menu(&s, anchor).len(), slot_menu(&s, tile_anchor).len());
        s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
        let view = s.header_view();
        let item = view.items.iter().find(|item| item.id == id).unwrap();
        assert!(item.has_variants && item.enabled && item.selected);
        assert_eq!(item.icon, s.command(CommandId::Airbrush).icon.unwrap());
        assert!(!item.label.is_empty());
        s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
            id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. },
        }], menu: None }).unwrap();
        invoke(&mut s, CommandId::Eraser);
        activate_slot(&mut s, anchor);
        assert!(s.command(CommandId::Airbrush).selected);
        assert!(s.state().customization.drawer.is_none());
        activate_slot(&mut s, anchor);
        assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, anchor);
    }
}

#[test]
fn family_shortcuts_cycle_full_membership_and_held_use_preserves_slot_memory() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    for &command in ToolFamily::Paint.commands().iter().cycle().take(ToolFamily::Paint.commands().len() * 2) {
        if command == ToolFamily::Paint.commands()[0] { invoke(&mut s, CommandId::Eraser); }
        key(&mut s, "b", true, false, false);
        key(&mut s, "b", false, false, false);
        assert!(s.command(command).selected);
    }
    let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
    s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
    key(&mut s, "b", true, false, false);
    assert!(s.command(CommandId::Brush).selected);
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Up, 1.));
    key(&mut s, "b", false, false, false);
    s.frame(3, 3).unwrap();
    assert!(s.command(CommandId::Airbrush).selected);
    assert_eq!(selected_slot_variant(&s, anchor), airbrush);
    invoke(&mut s, CommandId::Eraser);
    activate_slot(&mut s, anchor);
    assert!(s.command(CommandId::Airbrush).selected);
}

#[test]
fn tapping_family_keys_remembers_choices_and_blurring_held_use_restores_them() {
    for blur in [false, true] {
        let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        invoke(&mut s, CommandId::Eraser);
        key(&mut s, "b", true, false, false);
        key(&mut s, "b", false, false, false);
        let brush = ToolVariant::Command { command: CommandId::Brush };
        invoke(&mut s, CommandId::Eraser);
        assert_eq!(selected_slot_variant(&s, anchor), brush);
        activate_slot(&mut s, anchor);
        key(&mut s, "b", true, false, false);
        assert!(s.command(CommandId::Airbrush).selected);
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        if blur { s.input(UiInput::Blur).unwrap(); }
        else { key(&mut s, "b", false, false, false); }
        s.frame(3, 3).unwrap();
        assert!(s.command(CommandId::Brush).selected);
        invoke(&mut s, CommandId::Eraser);
        assert_eq!(selected_slot_variant(&s, anchor), brush);
    }
}

#[test]
fn workspace_capture_during_spring_and_modifier_holds_keeps_the_permanent_tool() {
    for modifier in [false, true] {
        let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing, ToolSlotId::Marquee]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
        s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 73. }).unwrap();
        let permanent = s.editing_state();
        if modifier {
            let mut settings = s.state().settings.clone();
            let mut holds = settings.hold_keys(Platform::Gtk);
            let hold = holds.iter_mut().find(|hold|
                hold.key == KeyChord::new("alt", Modifiers::default())).unwrap();
            hold.actions.insert(ToolCategory::Drawing, CommandId::Eraser.shortcut_id());
            settings.hold_keys = Some(holds);
            s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
            key(&mut s, "Alt_L", true, false, false);
            assert!(s.command(CommandId::Eraser).selected);
        } else {
            key(&mut s, "b", true, false, false);
            assert!(s.command(CommandId::Brush).selected);
        }
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        let during = s.editing_state();
        assert_eq!(during.preset, permanent.preset);
        assert_eq!(during.canvas_tool, permanent.canvas_tool);
        assert_eq!(during.tool_slots, permanent.tool_slots);
        assert_eq!(during.tools.drawing(), permanent.tools.drawing());
        let mut restored = session(Platform::Gtk);
        restored.restore_editing(during).unwrap();
        assert!(restored.command(CommandId::Airbrush).selected);
        assert_eq!(restored.state().brush.diameter, 73.);
        if modifier { key(&mut s, "Alt_L", false, false, false); }
        else { key(&mut s, "b", false, false, false); }
        let pending = s.editing_state();
        assert_eq!(pending.preset, permanent.preset);
        assert_eq!(pending.canvas_tool, permanent.canvas_tool);
        assert_eq!(pending.tool_slots, permanent.tool_slots);
        s.pen(event(&s, 2, PenPhase::Up, 1.));
        s.frame(3, 3).unwrap();
        assert!(s.command(CommandId::Airbrush).selected);
    }
}

#[test]
fn disabled_slot_choices_are_revalidated_before_they_change_memory() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    let remembered = selected_slot_variant(&s, anchor);
    let other = *ToolSlotId::Drawing.variants().iter().find(|&&variant| variant != remembered).unwrap();
    let stale_action = slot_choice(&s, anchor, other);
    assert!(s.dispatch(UiAction::ChooseToolVariant {
        anchor, variant: ToolVariant::Command { command: CommandId::Undo },
    }).is_err());
    assert_eq!(selected_slot_variant(&s, anchor), remembered);
    s.suspend_renderer().unwrap();
    assert!(slot_menu(&s, anchor).iter().all(|item| !item.enabled));
    assert!(s.dispatch(stale_action).is_err());
    assert_eq!(selected_slot_variant(&s, anchor), remembered);
    assert!(s.dispatch(UiAction::ChooseToolVariant {
        anchor, variant: ToolVariant::Command { command: CommandId::Undo },
    }).is_err());
}

#[test]
fn slot_choices_survive_layout_switch_and_editing_restart() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Marquee, ToolSlotId::Gradient]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    s.reveal_panel(Panel::Properties).unwrap();
    let original = selected_slot_variant(&s, anchor);
    let blank = s.capture_workspace().unwrap();
    let other = *ToolSlotId::Marquee.variants().iter().find(|&&variant| variant != original).unwrap();
    s.dispatch(slot_choice(&s, anchor, other)).unwrap();
    let gradient_anchor = DrawerAnchor::Tile { panel, tile: ids[1] };
    let gradient = *ToolSlotId::Gradient.variants().last().unwrap();
    s.dispatch(slot_choice(&s, gradient_anchor, gradient)).unwrap();
    let edited = s.capture_workspace().unwrap();
    assert_eq!(blank.history, edited.history, "variation choices are working state");
    s.adopt_workspace(PreparedWorkspace::new(blank).unwrap()).unwrap();
    assert_eq!(selected_slot_variant(&s, anchor), other);
    let encoded = serde_json::to_string(&edited).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(s.editing_state()).unwrap();
    restored.adopt_workspace(PreparedWorkspace::new(serde_json::from_str(&encoded).unwrap()).unwrap()).unwrap();
    assert_eq!(selected_slot_variant(&restored, anchor), other);
    assert_eq!(selected_slot_variant(&restored, gradient_anchor), gradient);
    invoke(&mut restored, CommandId::Eraser);
    activate_slot(&mut restored, anchor);
    assert!(restored.command(other.command()).selected);
}

#[test]
fn removing_slots_invalidates_open_menu_actions_and_undo_restores_the_choice() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
    s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
    let stale_action = slot_choice(&s, anchor, ToolVariant::Command { command: CommandId::Pen });
    customize(&mut s, CustomizationAction::RemoveTool { panel, tile: ids[0] });
    assert!(s.context_menu(ContextTarget::ToolVariants { anchor }).is_err());
    assert!(s.dispatch(stale_action).is_err());
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(selected_slot_variant(&s, anchor), airbrush);
    invoke(&mut s, CommandId::Eraser);
    activate_slot(&mut s, anchor);
    assert!(s.command(CommandId::Airbrush).selected);
    invoke(&mut s, CommandId::RedoWorkspace);
    assert!(s.context_menu(ContextTarget::ToolVariants { anchor }).is_err());
}

#[test]
fn duplicated_slot_toolbars_copy_memory_and_pinned_tools_stay_single_choices() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
    s.dispatch(slot_choice(&s, anchor, airbrush)).unwrap();
    invoke(&mut s, CommandId::Eraser);
    customize(&mut s, CustomizationAction::DuplicateToolbar { panel });
    let prompt_id = s.toolbar_prompt().unwrap().id;
    customize(&mut s, CustomizationAction::ConfirmToolbar { id: prompt_id });
    let duplicate = s.state().workspace.layout.panels.last().unwrap();
    assert_ne!(duplicate.id, panel);
    let copy = DrawerAnchor::Tile { panel: duplicate.id, tile: duplicate.tiles()[0].id };
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(selected_slot_variant(&s, copy), airbrush);
    let pencil = ToolVariant::Command { command: CommandId::Pencil };
    s.dispatch(slot_choice(&s, copy, pencil)).unwrap();
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(selected_slot_variant(&s, anchor), pencil, "permanent choices synchronize matching slots");
    assert_eq!(selected_slot_variant(&s, copy), pencil);
    let pinned_control = ToolbarControl::Brush { id: Tool::Airbrush.default_preset() };
    customize(&mut s, CustomizationAction::InsertTools { panel, before: None });
    let picker_id = s.tool_picker().unwrap().id;
    customize(&mut s, CustomizationAction::PickerSelect {
        id: picker_id,
        control: pinned_control, selected: true,
    });
    customize(&mut s, CustomizationAction::ConfirmTools { id: picker_id });
    let pinned = s.state().workspace.layout.panel(panel).unwrap().tiles().iter().find(|tile|
        tile.control == pinned_control).unwrap().id;
    let pinned_view = s.panel_view(panel).unwrap().tiles.into_iter().find(|tile| tile.id == Some(pinned)).unwrap();
    assert!(!pinned_view.has_variants);
    assert!(s.context_menu(ContextTarget::ToolVariants { anchor: DrawerAnchor::Tile { panel, tile: pinned } }).is_err());
    s.dispatch(UiAction::ActivateTile { panel, tile: pinned }).unwrap();
    assert!(s.command(CommandId::Airbrush).selected);
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(selected_slot_variant(&s, copy), airbrush);
}

#[test]
fn plain_transform_tools_select_after_activation_and_open_on_the_second_click() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        let mut s = session(platform);
        let mut workspace = s.state().workspace.clone();
        let panel = workspace.layout.add_toolbar(None, "Transform", &[ToolbarControl::Command { command: CommandId::ScaleRotate }]).unwrap();
        let tile = workspace.layout.panel(panel).unwrap().tiles()[0].id;
        let anchor = DrawerAnchor::Tile { panel, tile };
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
        assert!(!s.command(CommandId::ScaleRotate).selected);
        activate_slot(&mut s, anchor);
        assert!(s.content_bounds.busy());
        assert!(!s.command(CommandId::ScaleRotate).selected);
        s.engine.backend_mut().bounds_reply = Some(Ok(layer_core::Rect::EMPTY));
        s.frame(1, 1).unwrap();
        assert!(!s.content_bounds.busy());
        assert!(!s.command(CommandId::ScaleRotate).selected);
        assert!(s.state().customization.drawer.is_none());
        assert!(s.dispatch(UiAction::ActivateTile { panel, tile }).is_err());
        assert!(!s.command(CommandId::ScaleRotate).selected);
        s.fill_selection(rectangle([100., 100., 300., 300.])).unwrap();
        s.frame(2, 2).unwrap();
        activate_slot(&mut s, anchor);
        crate::session::test_support::finish_fixture_content_bounds(&mut s);
        assert!(s.command(CommandId::ScaleRotate).selected);
        assert!(s.command(CommandId::Move).selected);
        assert!(s.panel_view(panel).unwrap().tiles[0].choice.selected);
        assert!(s.state().customization.drawer.is_none());
        activate_slot(&mut s, anchor);
        let drawer = s.state().customization.drawer.as_ref().unwrap();
        assert_eq!(drawer.anchor, anchor);
        assert_eq!(drawer.columns, [vec![Panel::Brushes], vec![Panel::ToolSettings]]);
        activate_slot(&mut s, anchor);
        assert!(s.state().customization.drawer.is_none());
        invoke(&mut s, CommandId::CancelTransform);
        assert!(!s.command(CommandId::ScaleRotate).selected);
        s.suspend_renderer().unwrap();
        assert!(!s.command(CommandId::ScaleRotate).enabled);
        assert!(s.dispatch(UiAction::ActivateTile { panel, tile }).is_err());
        assert!(!s.command(CommandId::ScaleRotate).selected);
    }
}

#[test]
fn asynchronous_transform_slot_choices_commit_only_after_successful_activation() {
    for succeeds in [false, true] {
        let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Operation]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        s.fill_selection(rectangle([100., 100., 300., 300.])).unwrap();
        s.frame(1, 1).unwrap();
        let before = selected_slot_variant(&s, anchor);
        let transform = ToolVariant::Command { command: CommandId::ScaleRotate };
        s.dispatch(slot_choice(&s, anchor, transform)).unwrap();
        assert!(s.content_bounds.busy());
        assert_eq!(selected_slot_variant(&s, anchor), before);
        if succeeds {
            crate::session::test_support::finish_fixture_content_bounds(&mut s);
            assert_eq!(s.state().layer_tools.tool, LayerCanvasTool::Transform);
            assert_eq!(selected_slot_variant(&s, anchor), transform);
            invoke(&mut s, CommandId::CancelTransform);
        } else {
            s.engine.backend_mut().bounds_reply = Some(Err(layer_render::BackendError("bounds failed")));
            s.frame(2, 2).unwrap();
            assert!(!s.content_bounds.busy());
            assert_eq!(selected_slot_variant(&s, anchor), before);
        }
        invoke(&mut s, CommandId::Eraser);
        assert_eq!(selected_slot_variant(&s, anchor), if succeeds { transform } else { before });
    }
}

#[test]
fn tool_options_drawers_follow_variants_and_revalidate_moved_or_removed_origins() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing, ToolSlotId::Marquee]);
    let mut workspace = s.state().workspace.clone();
    workspace.layout.insert_tools(panel, None, &[ToolbarControl::TOOL_OPTIONS]).unwrap();
    let options = workspace.layout.panel(panel).unwrap().tiles().last().unwrap().id;
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
    let drawing = DrawerAnchor::Tile { panel, tile: ids[0] };
    let marquee = DrawerAnchor::Tile { panel, tile: ids[1] };
    let opener = DrawerAnchor::Tile { panel, tile: options };
    let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
    s.dispatch(slot_choice(&s, drawing, airbrush)).unwrap();
    activate_slot(&mut s, opener);
    assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, opener);
    assert_eq!(s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap().groups.len(), ToolSlotId::Drawing.variants().len());
    s.dispatch(slot_choice(&s, marquee, ToolSlotId::Marquee.variants()[1])).unwrap();
    assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, opener);
    let choices = s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap();
    assert!(choices.groups.is_empty());
    assert_eq!(choices.subtools.len(), ToolSlotId::Marquee.variants().len());
    s.dispatch(slot_choice(&s, drawing, airbrush)).unwrap();
    let stale = slot_choice(&s, drawing, ToolVariant::Command { command: CommandId::Pen });
    s.dispatch(UiAction::MoveTile {
        panel, tile: ids[0], target: DockTarget::Tile { panel: Panel::Toolbar, before: None }, viewport: [1200., 900.],
    }).unwrap();
    let moved = DrawerAnchor::Tile { panel: Panel::Toolbar, tile: ids[0] };
    assert_eq!(s.state().customization.drawer.as_ref().unwrap().anchor, opener);
    assert!(s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap().groups.iter().all(|choice|
        matches!(choice.action, UiAction::ChooseToolVariant { anchor, .. } if anchor == moved)));
    assert!(s.dispatch(stale).is_err());
    customize(&mut s, CustomizationAction::RemoveTool { panel: Panel::Toolbar, tile: ids[0] });
    let drawer = s.state().customization.drawer.as_ref().unwrap();
    assert_eq!(drawer.anchor, opener);
    assert!(drawer.tool_set.is_none());
}

#[test]
fn grouped_slot_drawer_availability_tracks_workspace_and_renderer_state() {
    let (mut s, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    invoke(&mut s, CommandId::Eraser);
    activate_slot(&mut s, anchor);
    activate_slot(&mut s, anchor);
    let available = |s: &UiSession<Recorder>| {
        let flags = s.state().tool_set.groups.iter().map(|choice| choice.enabled).collect::<Vec<_>>();
        assert_eq!(flags, slot_menu(s, anchor).iter().map(|choice| choice.enabled).collect::<Vec<_>>());
        assert_eq!(flags, s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap().groups.iter().map(|choice| choice.enabled).collect::<Vec<_>>());
        flags
    };
    assert!(available(&s).iter().all(|enabled| *enabled));
    s.set_workspace_access(crate::WorkspaceAccess::Loading);
    assert!(available(&s).iter().all(|enabled| !enabled));
    s.set_workspace_access(crate::WorkspaceAccess::Writable);
    assert!(available(&s).iter().all(|enabled| *enabled));
    s.suspend_renderer().unwrap();
    assert!(available(&s).iter().all(|enabled| !enabled));
}

#[test]
fn window_workspace_inheritance_replaces_slot_memory_and_keeps_document_tool_state() {
    let (mut previous, panel, ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing, ToolSlotId::Marquee]);
    let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
    let airbrush = ToolVariant::Command { command: CommandId::Airbrush };
    previous.dispatch(slot_choice(&previous, anchor, airbrush)).unwrap();
    invoke(&mut previous, CommandId::RectangleSelect);
    for parked in [false, true] {
        let mut next = if parked {
            let (mut s, old_panel, old_ids) = slot_fixture(Platform::Gtk, &[ToolSlotId::Drawing]);
            let old = DrawerAnchor::Tile { panel: old_panel, tile: old_ids[0] };
            s.dispatch(slot_choice(&s, old, ToolVariant::Command { command: CommandId::Pencil })).unwrap();
            invoke(&mut s, CommandId::Eraser);
            s
        } else { session(Platform::Gtk) };
        let document_tool = next.state().layer_tools.tool;
        let document_brush = next.state().brush.preset;
        next.inherit_window_state(&previous).unwrap();
        assert_eq!(next.state().layer_tools.tool, document_tool);
        assert_eq!(next.state().brush.preset, document_brush);
        assert_eq!(next.state().tool_slots, previous.state().tool_slots);
        invoke(&mut next, CommandId::Eraser);
        activate_slot(&mut next, anchor);
        assert!(next.command(CommandId::Airbrush).selected);
    }
}

#[test]
fn preset_icons_follow_catalog_rows_remembered_tiles_and_canvas_cursors() {
    for platform in Platform::ALL {
        for (preset, icon) in [
            (DefaultBrushPreset::Chisel, "marker"),
            (DefaultBrushPreset::SprayCan, "spray"),
        ] {
            let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Drawing]);
            let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
            s.state.settings.cursor_shape = CursorShape::Tool;
            s.state.settings.brush_outline = BrushOutline::Never;
            let id = preset as u32;
            assert_eq!(tools::brush_catalog().find(|item| item.id == id).unwrap().icon, icon);
            assert_eq!(tools::brush_categories().flat_map(|category| category.brushes)
                .find(|item| item.id == id).unwrap().icon, icon);
            s.dispatch(UiAction::SelectBrush { id }).unwrap();
            activate_slot(&mut s, anchor);
            let view = s.state().customization.drawer.as_ref().unwrap().tool_set.as_ref().unwrap();
            assert_eq!(view.subtools.iter().find(|item| item.preview == Some(id)).unwrap().icon, icon);
            s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
            assert_eq!(s.canvas_cursor().unwrap().segments[0].marker,
                layer_render::tool_cursor_marker(icon).unwrap());
            invoke(&mut s, CommandId::Eraser);
            let tile = s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap();
            assert!(!tile.choice.selected);
            assert_eq!(tile.choice.icon, icon);
            activate_slot(&mut s, anchor);
            assert_eq!(s.state().brush.preset, id);
            assert_eq!(s.canvas_cursor().unwrap().segments[0].marker,
                layer_render::tool_cursor_marker(icon).unwrap());
        }
        let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Drawing]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        s.state.settings.cursor_shape = CursorShape::Tool;
        s.state.settings.brush_outline = BrushOutline::Never;
        let retired = DefaultBrushPreset::DualTexture as u32;
        assert!(tools::brush_catalog().all(|item| item.id != retired));
        s.dispatch(UiAction::SelectBrush { id: retired }).unwrap();
        s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
        assert_eq!(s.canvas_cursor().unwrap().segments[0].marker,
            layer_render::tool_cursor_marker("decoration").unwrap());
        invoke(&mut s, CommandId::Eraser);
        let tile = s.panel_view(panel).unwrap().tiles.into_iter().find(|item| item.id == Some(ids[0])).unwrap();
        assert_eq!(tile.choice.icon, "decoration");
        activate_slot(&mut s, anchor);
        assert_eq!(s.state().brush.preset, retired);
    }
}

#[test]
fn fill_family_cycles_siblings_and_keeps_the_group_choice_after_temporary_use() {
    for platform in Platform::ALL {
        let (mut s, panel, ids) = slot_fixture(platform, &[ToolSlotId::Fill]);
        let anchor = DrawerAnchor::Tile { panel, tile: ids[0] };
        for command in ToolFamily::Fill.commands().iter().cycle().take(6) {
            key(&mut s, "f", true, false, false);
            key(&mut s, "f", false, false, false);
            assert!(s.command(*command).selected);
            assert_eq!(selected_slot_variant(&s, anchor).command(), *command);
        }
        let remembered = selected_slot_variant(&s, anchor);
        invoke(&mut s, CommandId::Hand);
        activate_slot(&mut s, anchor);
        assert_eq!(selected_slot_variant(&s, anchor), remembered);
        assert!(s.command(remembered.command()).selected);
        assert!(crate::shortcuts::hold_id("command.Fill").is_some());
        assert_eq!(s.state().settings.gesture_binding("touch.tap.4"), "command.ZenMode");
    }
}

#[test]
fn sketch_fill_header_remembers_its_tool_opens_tools_and_takes_a_bubble() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.set_viewport([1200., 900.], [1200, 900]).unwrap();
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(platform), ..WorkspaceState::default()
        }) }).unwrap();
        let control = ToolbarControl::ToolSlot { slot: ToolSlotId::Fill };
        let id = s.state().workspace.layout.header.entries().find(|e| e.item == HeaderItem::Tool { control }).unwrap().id;
        s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
            id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. },
        }], menu: None }).unwrap();
        let anchor = DrawerAnchor::Header { id };
        for command in [CommandId::LassoFill, CommandId::EncloseFill] {
            invoke(&mut s, command);
            invoke(&mut s, CommandId::Hand);
            let view = s.header_view();
            let item = view.items.iter().find(|item| item.id == id).unwrap();
            assert_eq!(item.resolved_control, Some(ToolbarControl::Command { command }));
            assert_eq!(item.icon, command.icon().unwrap());
            assert!(item.tears_bubble && !item.selected);
            activate_slot(&mut s, anchor);
            assert!(s.command(command).selected);
            activate_slot(&mut s, anchor);
            assert_eq!(s.state().customization.drawer.as_ref().unwrap().picker, Some(crate::DrawerPicker::FillAndShape));
            activate_slot(&mut s, anchor);
        }
        for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
            s.dispatch(UiAction::Bubble { action: BubbleAction::Drag {
                grab: BubbleGrab::Header { id }, phase, position: [640., 520.], viewport: [1200., 900.], velocity: None, drop_under: crate::DropSurface::Canvas,
            } }).unwrap();
        }
        assert_eq!(s.bubbles().len(), 1);
        assert_eq!(s.state().workspace.layout.bubbles.bubbles[0].source, BubbleSource::Control { control });
        assert!(s.command(CommandId::EncloseFill).selected);
        assert_eq!(s.bubbles()[0].rings.iter().map(|ring| ring.setting).collect::<Vec<_>>(), ["grain_depth"]);
        let bubble = s.bubbles()[0].clone();
        let position = bubble.rings[0].arc.point(0.75);
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bubble.id, phase, position, contact: None } }).unwrap();
        }
        assert!((s.region_tools.texture_strength - 1.5).abs() < 0.01);
    }
}

#[test]
fn sketch_fill_and_shape_drawer_sets_search_activation_memory_and_compat() {
    use crate::{BrushLibraryAction, DrawerPicker, DrawerPickerSource, EditingState, FigureShape, LibraryPage, Localizer, RulerKind, ToolSlotMemory, UiLanguage};
    use layer_core::GradientShape;

    let mut s = session(Platform::Gtk);
    s.set_viewport([1200., 900.], [1200, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let fill_id = s.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } } => Some(e.id),
        _ => None,
    }).expect("Sketch header Fill button");
    s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
        id: fill_id, bounds: Bounds { x: 800., y: 0., width: 48., height: 48. },
    }], menu: None }).unwrap();
    let anchor = DrawerAnchor::Header { id: fill_id };
    let header_item = |s: &UiSession<Recorder>| s.header_view().items.into_iter().find(|i| i.id == fill_id).unwrap();

    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "fill");
    activate_slot(&mut s, anchor);
    assert!(header_item(&s).selected);
    assert!(s.state().customization.drawer.is_none());

    activate_slot(&mut s, anchor);
    let drawer = s.state().customization.drawer.as_ref().expect("second tap opens Fill, Shape & Text");
    assert_eq!(drawer.picker, Some(DrawerPicker::FillAndShape));
    let bs = s.state().brush_settings.as_ref().expect("picker view");
    assert!(bs.anchored && bs.page == LibraryPage::Library && bs.library.is_none());
    let tp = bs.drawer_picker.as_ref().expect("drawer_picker");
    assert_eq!(tp.title.as_ref(), "Fill, Shape & Text");
    assert_eq!(
        tp.sets.iter().map(|s| match s.key { DrawerPickerSetKey::Slot { slot } => (slot, s.label.as_ref(), s.count), _ => unreachable!() }).collect::<Vec<_>>(),
        vec![
            (ToolSlotId::Fill, "Fill", 4),
            (ToolSlotId::Gradient, "Gradient", 3),
            (ToolSlotId::Figure, "Shape", 6),
            (ToolSlotId::Text, "Text", 6),
            (ToolSlotId::Ruler, "Ruler", 5),
        ],
    );
    assert_eq!(tp.rows.len(), 4);

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Figure } } }).unwrap();
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert_eq!(tp.source, DrawerPickerSource::Set { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Figure } });
    assert_eq!(tp.rows.len(), 6);

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "radia".into() } }).unwrap();
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert_eq!(tp.source, DrawerPickerSource::Search);
    assert_eq!(
        tp.rows.iter().map(|r| match r.key { DrawerPickerRowKey::Tool { variant } => (variant, r.location.as_deref()), _ => unreachable!() }).collect::<Vec<_>>(),
        vec![
            (ToolVariant::Gradient { shape: GradientShape::Radial }, Some("Gradient")),
            (ToolVariant::Ruler { kind: RulerKind::Radial }, Some("Ruler")),
        ],
    );

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: String::new() } }).unwrap();
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert_eq!(tp.source, DrawerPickerSource::Set { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Figure } });
    assert_eq!(tp.rows.len(), 6);

    assert!(s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::Hand } }).is_err());

    let rect_variant = ToolVariant::Figure { shape: FigureShape::Rectangle };
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: rect_variant }).unwrap();
    assert_eq!(header_item(&s).icon, "rectangle");
    assert!(header_item(&s).selected);
    assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::FillAndShape));

    activate_slot(&mut s, anchor);
    assert!(s.state().customization.drawer.is_none());

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "rectangle");

    activate_slot(&mut s, anchor);
    assert!(header_item(&s).selected);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: s.layer_interaction.figure.1 });

    let ruler_variant = ToolVariant::Ruler { kind: RulerKind::Straight };
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ruler_variant }).unwrap();
    assert!(header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "ruler");
    activate_slot(&mut s, anchor);
    assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::FillAndShape));

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "ruler");
    assert_eq!(s.state().tool_slots.fill_and_shape, Some(ruler_variant));

    activate_slot(&mut s, anchor);
    assert!(header_item(&s).selected);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Straight });

    invoke(&mut s, CommandId::DrawingBrush);

    let mask_layer = occurrence_token(s.engine.document().working.occurrence.unwrap());
    layer(&mut s, LayerAction::AddMask { id: mask_layer, replace: false });
    assert!(s.command_disabled_reason(CommandId::EncloseFill).is_some());
    assert!(s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::EncloseFill } }).is_err());
    invoke(&mut s, CommandId::EditLayerContent);

    let english = Localizer::shared(UiLanguage::English);
    let legacy_json = serde_json::json!({
        "tool_slots": { "choices": { "fill": { "type": "command", "command": "lasso_fill" } } }
    }).to_string();
    let restored = EditingState::restore(&legacy_json, &english);
    assert_eq!(restored.tool_slots.fill_and_shape, None);
    assert_eq!(restored.tool_slots.choices.get(&ToolSlotId::Fill), Some(&ToolVariant::Command { command: CommandId::LassoFill }));
    let mut s_legacy = session(Platform::Gtk);
    s_legacy.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    s_legacy.restore_editing(restored).unwrap();
    let legacy_fill = s_legacy.header_view().items.into_iter().find(|i| i.icon == "lasso-fill");
    assert!(legacy_fill.is_some());

    let bad: ToolSlotMemory = serde_json::from_str(r#"{"choices":{},"fill_and_shape":"corrupt"}"#).unwrap();
    assert_eq!(bad.fill_and_shape, None);
    let ruler_saved: ToolSlotMemory = serde_json::from_str(r#"{"choices":{},"fill_and_shape":{"type":"ruler","kind":"straight"}}"#).unwrap();
    assert_eq!(ruler_saved.fill_and_shape_choice(), ruler_variant);

    let mut paint = session(Platform::Gtk);
    paint.set_viewport([1400., 900.], [1400, 900]).unwrap();
    paint.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Illustrator.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let paint_fill_tile = paint.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::ToolSlot { slot: ToolSlotId::Fill }).unwrap().id;
    let paint_anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile: paint_fill_tile };
    activate_slot(&mut paint, paint_anchor);
    activate_slot(&mut paint, paint_anchor);
    assert_eq!(paint.state().customization.drawer.as_ref().unwrap().picker, None);
}

#[test]
fn sketch_fill_and_shape_drawer_text_group_balloons_phone_paint_restart_and_search() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1200., 900.], [1200, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let fill_id = s.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } } => Some(e.id),
        _ => None,
    }).expect("Sketch header Fill button");
    s.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
        id: fill_id, bounds: Bounds { x: 800., y: 0., width: 48., height: 48. },
    }], menu: None }).unwrap();
    let anchor = DrawerAnchor::Header { id: fill_id };
    let header_item = |s: &UiSession<Recorder>| s.header_view().items.into_iter().find(|i| i.id == fill_id).unwrap();

    activate_slot(&mut s, anchor);
    activate_slot(&mut s, anchor);
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert_eq!(tp.title.as_ref(), "Fill, Shape & Text");
    assert_eq!(
        tp.sets.iter().map(|set| match set.key { DrawerPickerSetKey::Slot { slot } => (slot, set.label.as_ref(), set.icon, set.count), _ => unreachable!() }).collect::<Vec<_>>(),
        vec![
            (ToolSlotId::Fill, "Fill", "fill", 4),
            (ToolSlotId::Gradient, "Gradient", "gradient", 3),
            (ToolSlotId::Figure, "Shape", "figure", 6),
            (ToolSlotId::Text, "Text", "text", 6),
            (ToolSlotId::Ruler, "Ruler", "ruler", 5),
        ],
    );

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Text } } }).unwrap();
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    let expected_variants = vec![
        ToolVariant::Command { command: CommandId::Text },
        ToolVariant::Balloon { shape: BalloonShape::Oval },
        ToolVariant::Balloon { shape: BalloonShape::Rounded },
        ToolVariant::Balloon { shape: BalloonShape::Cloud },
        ToolVariant::Balloon { shape: BalloonShape::Burst },
        ToolVariant::Balloon { shape: BalloonShape::Wavy },
    ];
    let row_variants: Vec<ToolVariant> = tp.rows.iter().map(|r| match r.key { DrawerPickerRowKey::Tool { variant } => variant, _ => unreachable!() }).collect();
    assert_eq!(row_variants, expected_variants);
    assert_eq!(
        tp.rows.iter().map(|r| r.item.label.as_ref()).collect::<Vec<_>>(),
        vec!["Text", "Oval Balloon", "Rounded Balloon", "Cloud Balloon", "Burst Balloon", "Wavy Balloon"],
    );
    for &v in &expected_variants {
        assert!(crate::tool_preview_id(v).is_some(), "{v:?} needs a preview picture");
    }

    for (query, expected) in [
        ("balloon", expected_variants[1..].to_vec()),
        ("bubble", expected_variants[1..].to_vec()),
        ("cloud", vec![ToolVariant::Balloon { shape: BalloonShape::Cloud }]),
        ("oval", vec![ToolVariant::Balloon { shape: BalloonShape::Oval }]),
        ("text", expected_variants.clone()),
    ] {
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: query.into() } }).unwrap();
        let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
        let found: Vec<_> = tp.rows.iter().map(|r| match r.key { DrawerPickerRowKey::Tool { variant } => (variant, r.location.as_deref()), _ => unreachable!() }).collect();
        assert_eq!(found, expected.into_iter().map(|v| (v, Some("Text"))).collect::<Vec<_>>(), "query={query}");
    }
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "ruler".into() } }).unwrap();
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert_eq!(tp.rows.len(), 5);
    assert!(tp.rows.iter().all(|r| r.location.as_deref() == Some("Ruler")));
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: String::new() } }).unwrap();

    let cloud = ToolVariant::Balloon { shape: BalloonShape::Cloud };
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: cloud }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Balloon);
    assert_eq!(s.balloons.options.shape, BalloonShape::Cloud);
    assert_eq!(s.state().layer_tools.balloon_shape, BalloonShape::Cloud);
    assert_eq!(s.state().tool_slots.fill_and_shape, Some(cloud));
    assert_eq!(s.state().tool_slots.choices.get(&ToolSlotId::Text), Some(&cloud));
    assert_eq!(header_item(&s).icon, "balloon-cloud");
    assert!(header_item(&s).selected);
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert!(tp.rows.iter().any(|r| r.key == DrawerPickerRowKey::Tool { variant: cloud } && r.item.selected));

    let burst = ToolVariant::Balloon { shape: BalloonShape::Burst };
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: burst }).unwrap();
    assert_eq!(s.balloons.options.shape, BalloonShape::Burst);
    assert_eq!(header_item(&s).icon, "balloon-burst");
    let tp = s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap();
    assert!(tp.rows.iter().any(|r| r.key == DrawerPickerRowKey::Tool { variant: burst } && r.item.selected));
    assert!(tp.rows.iter().any(|r| r.key == DrawerPickerRowKey::Tool { variant: cloud } && !r.item.selected));
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: cloud }).unwrap();

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "balloon-cloud");
    invoke(&mut s, CommandId::Balloon);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Balloon);
    assert_eq!(s.balloons.options.shape, BalloonShape::Cloud);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let restored = EditingState::restore(&saved, &Localizer::shared(UiLanguage::English));
    assert_eq!(restored.tool_slots.fill_and_shape, Some(cloud));
    assert_eq!(restored.tool_slots.choices.get(&ToolSlotId::Text), Some(&cloud));
    let mut restarted = session(Platform::Gtk);
    restarted.set_viewport([1200., 900.], [1200, 900]).unwrap();
    restarted.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    restarted.restore_editing(restored).unwrap();
    assert_eq!(restarted.balloons.options.shape, BalloonShape::Cloud);
    invoke(&mut restarted, CommandId::DrawingBrush);
    invoke(&mut restarted, CommandId::Balloon);
    assert_eq!(restarted.balloons.options.shape, BalloonShape::Cloud);
    invoke(&mut restarted, CommandId::DrawingBrush);
    let r_fill_id = restarted.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } } => Some(e.id),
        _ => None,
    }).unwrap();
    activate_slot(&mut restarted, DrawerAnchor::Header { id: r_fill_id });
    assert_eq!(restarted.layer_interaction.tool, LayerCanvasTool::Balloon);
    assert_eq!(restarted.balloons.options.shape, BalloonShape::Cloud);

    let (mut phone, phone_anchors) = phone_tile_session(WorkspacePreset::Painter, &[ToolbarControl::ToolSlot { slot: ToolSlotId::Fill }]);
    let phone_fill = phone_anchors[0];
    let burst = ToolVariant::Balloon { shape: BalloonShape::Burst };
    tap_anchor(&mut phone, phone_fill).unwrap();
    tap_anchor(&mut phone, phone_fill).unwrap();
    phone.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Text } } }).unwrap();
    phone.dispatch(UiAction::ChooseToolVariant { anchor: phone_fill, variant: burst }).unwrap();
    assert_eq!(phone.layer_interaction.tool, LayerCanvasTool::Balloon);
    assert_eq!(phone.balloons.options.shape, BalloonShape::Burst);
    assert_eq!(phone.state().tool_slots.fill_and_shape, Some(burst));

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut desk = session(Platform::Gtk);
        desk.set_viewport([1400., 900.], [1400, 900]).unwrap();
        desk.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: preset.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
        let text_tile = desk.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
            .find(|t| t.control == ToolbarControl::ToolSlot { slot: ToolSlotId::Text }).unwrap().id;
        let text_anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile: text_tile };
        let menu = desk.context_menu(ContextTarget::ToolVariants { anchor: text_anchor }).unwrap();
        assert_eq!(
            menu.sections[0].iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            vec!["Text", "Oval Balloon", "Rounded Balloon", "Cloud Balloon", "Burst Balloon", "Wavy Balloon"],
        );
        let wavy = ToolVariant::Balloon { shape: BalloonShape::Wavy };
        desk.dispatch(UiAction::ChooseToolVariant { anchor: text_anchor, variant: wavy }).unwrap();
        assert_eq!(desk.layer_interaction.tool, LayerCanvasTool::Balloon);
        assert_eq!(desk.balloons.options.shape, BalloonShape::Wavy);
        assert_eq!(desk.state().tool_slots.choices.get(&ToolSlotId::Text), Some(&wavy));
    }

    let unknown: ToolSlotMemory = serde_json::from_str(r#"{"choices":{"text":{"type":"future_tool"}},"fill_and_shape":{"type":"future_tool"}}"#).unwrap();
    assert_eq!(unknown.choices.get(&ToolSlotId::Text), None);
    assert_eq!(unknown.fill_and_shape, None);
    let legacy_balloon = EditingState::restore(
        r#"{"tool_slots":{"choices":{"text":{"type":"command","command":"balloon"}}}}"#,
        &Localizer::shared(UiLanguage::English),
    );
    let mut legacy_s = session(Platform::Gtk);
    legacy_s.restore_editing(legacy_balloon).unwrap();
    assert_eq!(legacy_s.state.slot_variant(ToolSlotId::Text), ToolVariant::Command { command: CommandId::Text });
}

fn phone_tile_session(preset: WorkspacePreset, controls: &[ToolbarControl]) -> (UiSession<Recorder>, Vec<DrawerAnchor>) {
    let mut s = transform_pixels::bake_session(true);
    s.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Android)).unwrap();
    s.state.phone.preset = preset;
    s.set_viewport([390., 844.], [390, 844]).unwrap();
    let missing: Vec<_> = controls.iter().copied().filter(|&c| !preset.phone_grid_tiles().contains(&crate::PhoneTileKind::Control(c))).collect();
    if !missing.is_empty() {
        s.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(preset, None, &missing)).unwrap();
    }
    let grid = s.state().effective_phone_grid().into_owned();
    let anchors = controls.iter().map(|&c| {
        let id = grid.tiles.iter().find(|t| t.kind == crate::PhoneTileKind::Control(c)).unwrap().id;
        DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) }
    }).collect();
    (s, anchors)
}

fn sketch_header_session(controls: &[ToolbarControl]) -> (UiSession<Recorder>, Vec<DrawerAnchor>) {
    let mut s = transform_pixels::bake_session(true);
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    for &control in controls {
        if !s.state().workspace.layout.header.entries().any(|e| e.item == HeaderItem::Tool { control }) {
            customize(&mut s, CustomizationAction::Header { action: HeaderAction::Add { zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control } } });
        }
    }
    let ids: Vec<_> = s.state().workspace.layout.header.entries().map(|e| e.id).collect();
    s.dispatch(UiAction::MeasureHeader { height: 60., items: ids.iter().enumerate().map(|(i, &id)| HeaderItemBounds {
        id, bounds: Bounds { x: 40. * i as f32, y: 6., width: 40., height: 48. },
    }).collect(), menu: None }).unwrap();
    let anchors = controls.iter().map(|&control| DrawerAnchor::Header {
        id: s.state().workspace.layout.header.entries().find(|e| e.item == HeaderItem::Tool { control }).unwrap().id,
    }).collect();
    (s, anchors)
}

fn tap_anchor(s: &mut UiSession<Recorder>, anchor: DrawerAnchor) -> Result<(), String> {
    let action = match anchor {
        DrawerAnchor::Header { id } => UiAction::ActivateHeaderItem { id },
        DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) } => UiAction::Phone { action: PhoneAction::ActivateTile { id } },
        _ => unreachable!(),
    };
    let result = s.dispatch(action).map(drop).map_err(|e| e.to_string());
    if s.content_bounds.busy() { reply_bounds(s, [0., 0., 16., 8.]); }
    result
}

fn shown_picker(s: &UiSession<Recorder>) -> Option<(DrawerPicker, String, Vec<String>, Vec<String>)> {
    let picker = s.state().customization.drawer.as_ref()?.picker?;
    let view = s.state().brush_settings.as_ref()?.drawer_picker.as_ref()?;
    Some((picker, view.title.to_string(), view.sets.iter().map(|x| x.label.to_string()).collect(), view.rows.iter().map(|r| r.item.label.to_string()).collect()))
}

#[test]
fn phone_fill_select_and_transform_tiles_match_desktop_sketch_in_every_workspace() {
    let fill = ToolbarControl::ToolSlot { slot: ToolSlotId::Fill };
    let select = ToolbarControl::Command { command: CommandId::Select };
    let transform = ToolbarControl::Command { command: CommandId::ScaleRotate };
    let buckets = [ToolbarControl::ToolSlot { slot: ToolSlotId::Bucket }, ToolbarControl::Command { command: CommandId::Fill }];
    let hold = |s: &UiSession<Recorder>, anchor| s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap().sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>();
    let (mut desktop, anchors) = sketch_header_session(&[fill, select]);
    let mut desktop_picker = |anchor| {
        invoke(&mut desktop, CommandId::DrawingBrush);
        tap_anchor(&mut desktop, anchor).unwrap();
        tap_anchor(&mut desktop, anchor).unwrap();
        (shown_picker(&desktop).unwrap(), hold(&desktop, anchor))
    };
    let (fill_picker, fill_hold) = desktop_picker(anchors[0]);
    let (select_picker, select_hold) = desktop_picker(anchors[1]);
    assert_eq!((fill_picker.0, fill_picker.1.as_str(), fill_picker.2.clone()), (DrawerPicker::FillAndShape, "Fill, Shape & Text", vec!["Fill".into(), "Gradient".into(), "Shape".into(), "Text".into(), "Ruler".into()]));
    assert_eq!((select_picker.0, select_picker.1.as_str()), (DrawerPicker::Select, "Select"));
    assert!(select_picker.3.iter().any(|row| row == "Move") && select_picker.3.iter().any(|row| row == "Crop"));

    for preset in WorkspacePreset::ALL {
        let (mut s, anchors) = phone_tile_session(preset, &[fill, select, transform, buckets[0], buckets[1]]);
        for (anchor, expected, expected_hold) in [(anchors[0], &fill_picker, &fill_hold), (anchors[1], &select_picker, &select_hold), (anchors[3], &fill_picker, &fill_hold), (anchors[4], &fill_picker, &fill_hold)] {
            invoke(&mut s, CommandId::DrawingBrush);
            tap_anchor(&mut s, anchor).unwrap();
            assert!(s.state().customization.drawer.is_none(), "{preset:?} {anchor:?}: the first tap picks the tool");
            tap_anchor(&mut s, anchor).unwrap();
            assert_eq!(shown_picker(&s).as_ref(), Some(expected), "{preset:?} {anchor:?}: the second tap opens desktop Sketch's menu");
            assert_eq!(&hold(&s, anchor), expected_hold, "{preset:?} {anchor:?}: the hold menu offers what desktop Sketch offers");
            tap_anchor(&mut s, anchor).unwrap();
            assert!(s.state().customization.drawer.is_none(), "{preset:?} {anchor:?}: a third tap closes it");
        }
        invoke(&mut s, CommandId::DrawingBrush);
        tap_anchor(&mut s, anchors[2]).unwrap();
        assert!(s.operation.transforming(), "{preset:?}: Transform starts on the first tap");
        tap_anchor(&mut s, anchors[2]).unwrap();
        assert!(!s.operation.transforming() && s.state().customization.drawer.is_none(), "{preset:?}: the second tap applies like desktop Sketch");
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "{preset:?}");
    }
}

#[test]
fn every_phone_tile_behaves_like_the_same_tile_in_desktop_sketch() {
    let mut controls: Vec<ToolbarControl> = Vec::new();
    let preset_controls = WorkspacePreset::ALL.iter().flat_map(|p| p.phone_grid_tiles().iter().filter_map(|k| k.control()));
    let insertable = customization::tool_catalog(Platform::Android).into_iter().map(|choice| choice.control).filter(|&c| {
        matches!(c, ToolbarControl::Command { .. } | ToolbarControl::ToolSlot { .. } | ToolbarControl::Panel { .. } | ToolbarControl::Color)
            && crate::phone::tool_allowed(c) && !c.opens_menu() && (c.tool_group().is_some() || c.has_drawer_in(true) || c.has_drawer_in(false))
    });
    for control in preset_controls.chain(insertable) {
        if !controls.contains(&control) { controls.push(control); }
    }
    let mut desktop = transform_pixels::bake_session(true);
    desktop.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    controls.retain(|&control| desktop.state().workspace.layout.header.entries().any(|e| e.item == HeaderItem::Tool { control })
        || desktop.try_mutate_session(|m| m.workspace.layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control }])).is_ok());
    assert!(controls.len() > 40, "{controls:?}");
    let reset = |s: &mut UiSession<Recorder>| {
        if s.operation.transforming() { invoke(s, CommandId::CancelTransform); }
        invoke(s, CommandId::DrawingBrush);
        s.state.customization.drawer = None;
    };
    let observe = |s: &mut UiSession<Recorder>, anchor: DrawerAnchor| {
        reset(s);
        let (face, double_click) = match anchor {
            DrawerAnchor::Header { id } => s.header_view().items.into_iter().find(|i| i.id == id).map(|i| ((i.resolved_control, i.has_variants), i.double_click)),
            _ => s.state().phone_bar().unwrap().tiles.into_iter().find(|t| DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(t.id) } == anchor)
                .and_then(|t| t.tile).map(|v| ((Some(v.resolved_control), v.has_variants), v.double_click)),
        }.unzip();
        let hold = s.context_menu(ContextTarget::ToolVariants { anchor }).map(|m| m.sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>()).ok();
        let shown = |s: &UiSession<Recorder>, result: bool| {
            let drawer = s.state().customization.drawer.as_ref().map(|d| {
                let title = s.state().brush_settings.as_ref().and_then(|b| b.drawer_picker.as_ref().map(|p| p.title.to_string()).or_else(|| b.library.as_ref().map(|l| l.eyebrow.to_string())));
                (d.picker, if d.sets_column { vec![Panel::Brushes] } else { d.panels().collect::<Vec<_>>() }, d.picker.and(title))
            });
            (result, s.layer_interaction.tool, s.operation.transforming(), drawer)
        };
        let taps: Vec<_> = (0..3).map(|_| {
            let result = tap_anchor(s, anchor).is_ok();
            shown(s, result)
        }).collect();
        let double_click = double_click.flatten().map(|action| {
            reset(s);
            let first = tap_anchor(s, anchor).is_ok();
            let result = s.dispatch(action).is_ok();
            shown(s, first && result)
        });
        (face, hold, taps, double_click)
    };
    let room = WorkspacePreset::ALL.iter().map(|p| crate::PhoneLayout::MAX_TILES - p.phone_grid_tiles().len()).min().unwrap();
    for chunk in controls.chunks(room) {
        let (mut desktop, anchors) = sketch_header_session(chunk);
        let expected: Vec<_> = anchors.into_iter().map(|anchor| observe(&mut desktop, anchor)).collect();
        for preset in WorkspacePreset::ALL {
            let (mut s, anchors) = phone_tile_session(preset, chunk);
            for ((control, desktop), anchor) in chunk.iter().zip(&expected).zip(anchors) {
                assert_eq!(&observe(&mut s, anchor), desktop, "{preset:?} phone {control:?} must behave like desktop Sketch");
            }
        }
    }
}

#[test]
fn phone_transform_bars_offer_what_desktop_sketch_offers_in_every_workspace() {
    let transform_bar = |s: &mut UiSession<Recorder>| {
        invoke(s, CommandId::ScaleRotate);
        if s.content_bounds.busy() { reply_bounds(s, [0., 0., 16., 8.]); }
        let bar = s.state.canvas_bar.clone().unwrap();
        let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat();
        (bar.context.kind, more.into_iter().map(|item| item.label).collect::<Vec<_>>())
    };
    let expected = transform_bar(&mut sketch_header_session(&[]).0);
    assert!(!expected.1.is_empty());
    for preset in WorkspacePreset::ALL {
        assert_eq!(transform_bar(&mut phone_tile_session(preset, &[]).0), expected, "{preset:?}");
    }
}

#[test]
fn saved_toolbars_and_sets_open_retired_brushes_and_show_current_names() {
    let english = Localizer::shared(UiLanguage::English);
    let round_watercolor = DefaultBrushPreset::WatercolorWash as u32;
    let retired: Vec<u32> = DefaultBrushPreset::ALL.into_iter().map(|preset| preset as u32).filter(|&id| tools::is_retired(id)).collect();
    let mut editing = session(Platform::Gtk).editing_state();
    let set = editing.tools.new_set(Tool::Brush, crate::LibraryKey::Main, &english).unwrap();
    editing.tools.members.insert(set, retired.clone());
    let own = editing.tools.duplicate(round_watercolor, &english).unwrap();
    editing.tools.rename(own, "Round Wash", &english).unwrap();
    let editing = serde_json::to_string(&editing).unwrap();
    let saved: Vec<u32> = retired.iter().copied().chain([round_watercolor, own]).collect();
    let controls: Vec<_> = saved.iter().map(|&id| ToolbarControl::Brush { id }).collect();
    let (s, panel, tiles) = group_fixture(Platform::Gtk, &controls);
    let workspace = serde_json::to_string(&s.state().workspace).unwrap();

    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&editing, &english)).unwrap();
    restored.dispatch(UiAction::RestoreWorkspace { workspace: serde_json::from_str(&workspace).unwrap() }).unwrap();
    assert_eq!(crate::brush_library::ResolvedLibrary::of(&restored.tools).brushes_of(set), retired);
    let names = [round_watercolor, own].map(|id| crate::customization::tile_copy(restored.state(), ToolbarControl::Brush { id }).0.label);
    assert_eq!(names, ["Round Watercolor", "Round Wash"]);
    for (id, tile) in saved.into_iter().zip(tiles) {
        activate_slot(&mut restored, DrawerAnchor::Tile { panel, tile });
        assert_eq!(restored.state().brush.preset, id);
    }
}

#[test]
fn tool_slots_return_to_a_retired_brush() {
    let retired: Vec<u32> = DefaultBrushPreset::ALL.into_iter().map(|preset| preset as u32).filter(|&id| tools::is_retired(id)).collect();
    let controls: Vec<_> = ToolSlotId::ALL.into_iter().map(|slot| ToolbarControl::ToolSlot { slot })
        .chain(retired.iter().map(|&id| ToolbarControl::Brush { id })).collect();
    let (mut s, panel, tiles) = group_fixture(Platform::Gtk, &controls);
    let mut returned = 0;
    for (id, brush_tile) in retired.into_iter().zip(&tiles[ToolSlotId::ALL.len()..]) {
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        for (slot, &tile) in ToolSlotId::ALL.into_iter().zip(&tiles) {
            if s.state().tool_slots.choices.get(&slot) != Some(&ToolVariant::BrushPreset { id }) { continue; }
            invoke(&mut s, CommandId::Hand);
            activate_slot(&mut s, DrawerAnchor::Tile { panel, tile });
            assert_eq!(s.state().brush.preset, id, "{slot:?}");
            assert!(s.panel_view(panel).unwrap().tiles.iter().find(|item| item.id == Some(*brush_tile)).unwrap().choice.selected, "{id}");
            returned += 1;
        }
    }
    assert!(returned > 0);
}

#[test]
fn sketch_select_drawer_and_icon_behaviour_on_paint_and_vector_layers() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1400., 900.], [1400, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    let select_id = s
        .state()
        .workspace
        .layout
        .header
        .entries()
        .find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Select } } => Some(e.id),
            _ => None,
        })
        .unwrap();
    let anchor = DrawerAnchor::Header { id: select_id };
    s.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds {
            id: select_id,
            bounds: Bounds { x: 400., y: 6., width: 48., height: 48. },
        }], menu: None,
    })
    .unwrap();
    let header_item = |s: &UiSession<Recorder>| {
        s.header_view().items.into_iter().find(|i| i.id == select_id).unwrap()
    };

    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "lasso");
    activate_slot(&mut s, anchor);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Select);
    assert!(header_item(&s).selected);
    assert!(s.state().customization.drawer.is_none());

    activate_slot(&mut s, anchor);
    assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));
    let tp = s.state().brush_settings.as_ref().and_then(|v| v.drawer_picker.as_ref()).unwrap();
    assert_eq!(tp.picker, DrawerPicker::Select);
    assert_eq!(tp.source, DrawerPickerSource::List);
    assert!(tp.sets.is_empty());
    assert!(tp.search_query.is_empty());
    assert_eq!(tp.title.as_ref(), "Select");
    let paint_rows: Vec<_> = tp.rows.iter().map(|r| match r.key { DrawerPickerRowKey::Tool { variant } => (r.section, variant, r.item.label.as_ref()), _ => unreachable!() }).collect();
    assert_eq!(
        paint_rows,
        vec![
            (0, ToolVariant::Command { command: CommandId::Lasso }, "Lasso selection"),
            (0, ToolVariant::Command { command: CommandId::RectangleSelect }, "Rectangle select"),
            (0, ToolVariant::Command { command: CommandId::EllipseSelect }, "Ellipse select"),
            (0, ToolVariant::Command { command: CommandId::PolygonSelect }, "Polygonal lasso"),
            (1, ToolVariant::Command { command: CommandId::AutoSelect }, "Auto select"),
            (1, ToolVariant::Command { command: CommandId::ColorSelect }, "Select by color"),
            (1, ToolVariant::Command { command: CommandId::TonalSelect }, "Tonal range"),
            (2, ToolVariant::Command { command: CommandId::SelectionBrush }, "Paint selection"),
            (3, ToolVariant::Command { command: CommandId::Move }, "Move"),
            (3, ToolVariant::Command { command: CommandId::Crop }, "Crop"),
        ]
    );

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "crop".into() } }).unwrap();
    assert!(s.state().brush_settings.as_ref().and_then(|v| v.drawer_picker.as_ref()).unwrap().search_query.is_empty());

    activate_slot(&mut s, anchor);
    assert!(s.state().customization.drawer.is_none());

    activate_slot(&mut s, anchor);
    let rect = ToolVariant::Command { command: CommandId::RectangleSelect };
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: rect }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Selection { kind: SelectionTool::Rectangle });
    assert_eq!(header_item(&s).icon, "rectangle-select");

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "rectangle-select");
    activate_slot(&mut s, anchor);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Selection { kind: SelectionTool::Rectangle });
    assert!(s.state().customization.drawer.is_none());

    activate_slot(&mut s, anchor);
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::Move } }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert!(header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "move-layer");
    let paint_layer = occurrence_token(s.engine.document().working.occurrence.unwrap());
    activate_slot(&mut s, anchor);
    assert!(s.state().customization.drawer.is_none());
    layer(&mut s, LayerAction::Lock { id: paint_layer, value: true });
    assert!(header_item(&s).enabled);
    activate_slot(&mut s, anchor);
    assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));
    let locked_rows = &s.state().brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap().rows;
    assert!(locked_rows.iter().find(|r| r.key == DrawerPickerRowKey::Tool { variant: ToolVariant::Command { command: CommandId::Lasso } }).unwrap().item.enabled);
    assert!(locked_rows.iter().find(|r| r.key == DrawerPickerRowKey::Tool { variant: ToolVariant::Command { command: CommandId::Crop } }).unwrap().item.enabled);
    assert!(s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::EditPoints } }).is_err());
    layer(&mut s, LayerAction::Lock { id: paint_layer, value: false });

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "rectangle-select");

    activate_slot(&mut s, anchor);
    activate_slot(&mut s, anchor);
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::Crop } }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Crop);
    assert!(header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "crop");
    let image_menu = s.application_menu(ApplicationMenu::Image);
    assert!(image_menu.sections.iter().flatten().any(|i| i.action == Some(UiAction::Invoke { command: CommandId::Crop })));
    activate_slot(&mut s, anchor);
    assert!(s.state().customization.drawer.is_none());
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Crop);
    activate_slot(&mut s, anchor);
    assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Crop);
    invoke(&mut s, CommandId::CancelTransform);
    invoke(&mut s, CommandId::DrawingBrush);
    assert_eq!(header_item(&s).icon, "rectangle-select");

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored
        .dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();
    restored.restore_editing(saved).unwrap();
    assert_eq!(restored.header_view().items.into_iter().find(|i| i.id == select_id).unwrap().icon, "rectangle-select");

    activate_slot(&mut s, anchor);
    activate_slot(&mut s, anchor);
    invoke(&mut s, CommandId::NewVectorLayer);
    let vec_tp = s.state().brush_settings.as_ref().and_then(|v| v.drawer_picker.as_ref()).unwrap();
    let vec_rows: Vec<_> = vec_tp.rows.iter().map(|r| match r.key { DrawerPickerRowKey::Tool { variant } => (r.section, variant, r.item.label.as_ref()), _ => unreachable!() }).collect();
    assert_eq!(
        vec_rows,
        vec![
            (0, ToolVariant::Command { command: CommandId::Move }, "Object"),
            (0, ToolVariant::Command { command: CommandId::EditPoints }, "Edit points"),
            (0, ToolVariant::Command { command: CommandId::CorrectLine }, "Correct line"),
            (1, ToolVariant::Command { command: CommandId::Lasso }, "Lasso selection"),
            (1, ToolVariant::Command { command: CommandId::RectangleSelect }, "Rectangle select"),
            (1, ToolVariant::Command { command: CommandId::EllipseSelect }, "Ellipse select"),
            (1, ToolVariant::Command { command: CommandId::PolygonSelect }, "Polygonal lasso"),
            (2, ToolVariant::Command { command: CommandId::AutoSelect }, "Auto select"),
            (2, ToolVariant::Command { command: CommandId::ColorSelect }, "Select by color"),
            (2, ToolVariant::Command { command: CommandId::TonalSelect }, "Tonal range"),
            (3, ToolVariant::Command { command: CommandId::SelectionBrush }, "Paint selection"),
            (4, ToolVariant::Command { command: CommandId::Crop }, "Crop"),
        ]
    );
    s.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Command { command: CommandId::EditPoints } }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
    assert!(header_item(&s).selected);
    assert_eq!(header_item(&s).icon, "edit-points");
    invoke(&mut s, CommandId::DrawingBrush);
    assert_eq!(header_item(&s).icon, "rectangle-select");

    let mut legacy = session(Platform::Gtk);
    let mut legacy_layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    legacy_layout.header.replace_tool(CommandId::Select, CommandId::Lasso);
    legacy
        .dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout: legacy_layout, ..WorkspaceState::default() }),
        })
        .unwrap();
    let lasso_id = legacy
        .state()
        .workspace
        .layout
        .header
        .entries()
        .find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Lasso } } => Some(e.id),
            _ => None,
        })
        .unwrap();
    let lasso_anchor = DrawerAnchor::Header { id: lasso_id };
    legacy.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds {
            id: lasso_id,
            bounds: Bounds { x: 400., y: 6., width: 48., height: 48. },
        }], menu: None,
    }).unwrap();
    activate_slot(&mut legacy, lasso_anchor);
    activate_slot(&mut legacy, lasso_anchor);
    assert_eq!(legacy.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));
    let menu = legacy.tool_variants_menu(lasso_anchor).unwrap();
    assert_eq!(menu.sections.len(), 4);

    let mut phone = session(Platform::Android);
    phone
        .dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Android),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();
    phone
        .try_mutate_session(|m| {
            m.workspace.layout.insert_phone_tools(
                WorkspacePreset::Painter,
                None,
                &[ToolbarControl::Command { command: CommandId::Select }],
            )
        })
        .unwrap();
    let phone_tile = phone.state().effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Select }))
        .unwrap().id;
    phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
    assert_eq!(phone.layer_interaction.tool, LayerCanvasTool::Select);
    assert!(phone.state().customization.drawer.is_none());
    phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
    assert_eq!(phone.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Select));
    phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_tile } }).unwrap();
    assert!(phone.state().customization.drawer.is_none());

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut classic = session(Platform::Gtk);
        classic.set_viewport([1400., 900.], [1400, 900]).unwrap();
        classic
            .dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(WorkspaceState {
                    layout: preset.layout(Platform::Gtk),
                    ..WorkspaceState::default()
                }),
            })
            .unwrap();
        let control = ToolbarControl::Command { command: CommandId::Select };
        assert_eq!(control.drawer_picker_in(classic.state().workspace.layout.fixed_settings()), None);
        let drawer = ContentDrawer::for_control_in(
            control,
            DrawerAnchor::Tile { panel: Panel::Toolbar, tile: 1 },
            classic.state().workspace.layout.fixed_settings(),
        )
        .unwrap();
        assert_eq!(drawer.picker, None);
        assert_eq!(drawer.columns, vec![vec![Panel::Tools], vec![Panel::ToolSettings]]);
    }
}

#[test]
fn eyedropper_double_click_shows_the_picker_list_with_source_and_sample_size_in_sketch_and_on_phones() {
    let eye = ToolbarControl::Command { command: CommandId::Eyedropper };
    let opened = |s: &mut UiSession<Recorder>, anchor: DrawerAnchor, double: UiAction| {
        tap_anchor(s, anchor).unwrap();
        s.dispatch(double).unwrap();
        let panels: Vec<_> = s.state().customization.drawer.as_ref().unwrap().panels().collect();
        let sampler = s.state().tool_settings_panel().rows.iter().any(|r| matches!(r, crate::ToolPanelRow::Sampler { source: Some(_), .. }));
        (panels, sampler)
    };
    let expected = (vec![Panel::Brushes, Panel::ToolSettings], true);
    let (mut sketch, anchors) = sketch_header_session(&[eye]);
    let double = sketch.header_view().items.into_iter().find(|i| DrawerAnchor::Header { id: i.id } == anchors[0]).and_then(|i| i.double_click).unwrap();
    assert_eq!(opened(&mut sketch, anchors[0], double), expected, "desktop Sketch");
    for preset in WorkspacePreset::ALL {
        let (mut s, anchors) = phone_tile_session(preset, &[eye]);
        let double = s.state().phone_bar().unwrap().tiles.into_iter().find(|t| DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(t.id) } == anchors[0])
            .and_then(|t| t.tile).and_then(|v| v.double_click).unwrap();
        assert_eq!(opened(&mut s, anchors[0], double), expected, "{preset:?} phone");
    }
}

type SelectLayer = Box<dyn Fn(&mut UiSession<Recorder>)>;
fn every_kind_of_layer() -> (UiSession<Recorder>, Vec<(&'static str, bool, SelectLayer)>) {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let current = |s: &UiSession<Recorder>| occurrence_token(s.engine.document().working.occurrence.unwrap());
    let text = current(&s);
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    let group = current(&s);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let paint = current(&s);
    layer(&mut s, LayerAction::NewVector);
    let vector = current(&s);
    for id in [paint, vector] { layer(&mut s, LayerAction::AddMask { id, replace: false }); }
    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "gaussian_blur".into() } }).unwrap();
    let filter = current(&s);
    let source = layer_core::color::source::rgba8_source([32; 2], |_, _| [255; 4]);
    let (image, edit) = s.engine.document().create_object_layer_edit("Photo", layer_core::ImageObject::new(source.into()), None, 0).unwrap();
    s.engine.apply_edit(edit).unwrap();
    let image = occurrence_token(image);
    let select = |id, mask| -> SelectLayer { Box::new(move |s| layer(s, LayerAction::Select { id, mask })) };
    let kinds: Vec<(&'static str, bool, SelectLayer)> = vec![
        ("paint", false, select(paint, false)),
        ("vector", true, select(vector, false)),
        ("group", false, select(group, false)),
        ("text", true, select(text, false)),
        ("filter", false, select(filter, false)),
        ("image", true, select(image, false)),
        ("mask of a paint layer", false, select(paint, true)),
        ("mask of a vector layer", false, select(vector, true)),
        ("several layers", false, Box::new(move |s| {
            layer(s, LayerAction::Select { id: vector, mask: false });
            layer(s, LayerAction::ToggleSelection { id: paint });
        })),
        ("no layer", false, Box::new(|s| {
            let mut working = s.engine.document().working.clone();
            (working.occurrence, working.target) = (None, None);
            working.layer_selection.clear();
            s.layer_edit(layer_core::Edit::Working(working)).unwrap();
            s.refresh_document();
        })),
    ];
    (s, kinds)
}

#[test]
fn the_move_tool_has_one_name_and_icon_for_the_selected_layer_everywhere() {
    let (mut s, kinds) = every_kind_of_layer();
    let slot = ToolbarControl::ToolSlot { slot: ToolSlotId::Operation };
    let variant = ToolVariant::Command { command: CommandId::Move };
    let mut workspace = s.state().workspace.clone();
    let panel = workspace.layout.add_toolbar(None, "Move", &[slot, ToolbarControl::Command { command: CommandId::Move }]).unwrap();
    let tiles: Vec<u32> = workspace.layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect();
    workspace.layout.insert_phone_tools(s.state.phone.preset, None, &[slot]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
    let header = add_group_header(&mut s, slot);
    s.state.settings.cursor_shape = CursorShape::Tool;
    s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
    kinds[0].2(&mut s);
    invoke(&mut s, CommandId::Move);
    for (kind, objects, select) in &kinds {
        select(&mut s);
        let (name, icon) = if *objects { ("Object", "move") } else { ("Move", "move-layer") };
        let mut seen: Vec<(&str, String, String)> = Vec::new();
        for command in [s.command(CommandId::Move), s.state.commands.iter().find(|c| c.id == CommandId::Move).unwrap().clone()] {
            assert!(command.tooltip.starts_with(name), "{kind}: {}", command.tooltip);
            seen.push(("command", command.label.to_string(), command.icon.unwrap().into()));
        }
        for tile in s.panel_view(panel).unwrap().tiles.into_iter().filter(|tile| tiles.contains(&tile.id.unwrap())).chain(s.state.phone_tools().into_iter().filter(|tile| tile.choice.control == slot)) {
            assert!(tile.tooltip.starts_with(&format!("{name} · Operation")), "{kind}: {}", tile.tooltip);
            seen.push(("tile", tile.choice.label, tile.choice.icon.into()));
        }
        let item = s.header_view().items.into_iter().find(|item| DrawerAnchor::Header { id: item.id } == header).unwrap();
        seen.push(("title bar", item.label.split(" · ").next().unwrap().into(), item.icon.into()));
        for view in [&s.state.tool_set, &s.state.tool_panels.tools] {
            assert_eq!((view.subtools[0].label.as_ref(), view.subtools[0].icon), ("Transform", "transform"), "{kind}");
            let item = view.subtools.iter().find(|item| item.selected).unwrap();
            seen.push(("tool set", item.label.to_string(), item.icon.into()));
        }
        let item = slot_menu(&s, header).into_iter().find(|item| matches!(item.action, Some(UiAction::ChooseToolVariant { variant: v, .. }) if v == variant)).unwrap();
        seen.push(("menu", item.label, item.icon.unwrap().trim_start_matches("layer-").trim_end_matches("-symbolic").into()));
        seen.push(("settings bar", s.state.settings_bar_title("move"), icon.into()));
        seen.push(("search", s.command_catalog().into_iter().find(|entry| entry.id == "command.move").unwrap().label.to_string(), icon.into()));
        let marker = layer_render::TOOL_CURSOR_ICONS[s.canvas_cursor().unwrap().segments[0].marker as usize - 7].0;
        seen.push(("cursor", name.into(), marker.into()));
        let transform = s.command(CommandId::ScaleRotate);
        assert_eq!((transform.label.as_ref(), transform.icon), ("Transform", Some("transform")), "{kind}");
        assert!(transform.tooltip.starts_with("Transform"), "{kind}: {}", transform.tooltip);
        assert_eq!(s.command_catalog().iter().filter(|entry| entry.label == name).count(), 1, "{kind}: one entry called {name}");
        assert_eq!(seen.len(), 12);
        for (place, label, drawn) in seen { assert_eq!((label.as_str(), drawn.as_str()), (name, icon), "{kind}, {place}"); }
    }
    assert_eq!(ToolbarControl::Command { command: CommandId::Move }.icon(), "move-layer");
    let settings = Localizer::shared(UiLanguage::English);
    assert_eq!(CommandId::Move.localized_label(&settings).as_ref(), "Move");
    assert_eq!(ToolSlotId::Operation.label(&settings), "Operation");
}
