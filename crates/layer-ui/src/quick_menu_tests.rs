#[test]
fn quick_menu_starter_has_five_tabs_nine_tiles_and_paint_tools_without_color_or_dividers() {
    let english = Localizer::shared(UiLanguage::English);
    let starter = starter_quick_menu();
    assert_eq!(starter.id, STARTER_QUICK_MENU_ID);
    assert!(starter.openers.is_none());
    assert_eq!(starter.tabs.len(), 5);
    assert_eq!(starter.tabs[0].title(&english), "Essentials");
    assert_eq!(starter.tabs[0].icon(), "toolbar");
    match &starter.tabs[0].content {
        QuickMenuTabContent::Toolbar { tile_style, tiles, .. } => {
            assert_eq!(*tile_style, TileStyle::Medium);
            assert_eq!(tiles.len(), 9);
            let controls: Vec<_> = tiles.iter().map(|t| t.control).collect();
            assert_eq!(controls, [
                ToolbarControl::Brush { id: DefaultBrushPreset::Pencil as u32 },
                ToolbarControl::Brush { id: DefaultBrushPreset::GPen as u32 },
                ToolbarControl::Brush { id: DefaultBrushPreset::LoadedOil as u32 },
                ToolbarControl::Command { command: CommandId::FlipHorizontal },
                ToolbarControl::Command { command: CommandId::Eraser },
                ToolbarControl::Command { command: CommandId::NewSymmetryRuler },
                ToolbarControl::Command { command: CommandId::AddLayer },
                ToolbarControl::Panel { panel: Panel::Layers },
                ToolbarControl::Command { command: CommandId::ScaleRotate },
            ]);
        }
        other => panic!("expected toolbar tab, got {other:?}"),
    }
    assert_eq!(starter.tabs[1].panel(), Panel::Brushes);
    match &starter.tabs[2].content {
        QuickMenuTabContent::Toolbar { tile_style, tiles, .. } => {
            assert_eq!(*tile_style, TileStyle::Medium);
            assert!(!tiles.is_empty());
            assert!(tiles.iter().all(|t| !matches!(t.control, ToolbarControl::Color | ToolbarControl::Divider)));
            let expected_len = crate::layout::PAINT_TOOLS_CONTROLS
                .iter()
                .filter(|c| !matches!(c, ToolbarControl::Color | ToolbarControl::Divider))
                .count();
            assert_eq!(tiles.len(), expected_len);
        }
        other => panic!("expected tools toolbar tab, got {other:?}"),
    }
    assert_eq!(starter.tabs[3].panel(), Panel::Color);
    assert_eq!(starter.tabs[4].panel(), Panel::Palettes);
}

#[test]
fn color_and_layers_menus_open_on_their_own_keys_and_yield_them() {
    let shift = |key: &str| KeyChord::new(key, Modifiers { shift: true, ..Modifiers::default() });
    let opens = |settings: &Settings, key: &str| settings.quick_menu_for_key(&shift(key), Platform::Gtk);
    for keymap in crate::keymaps::KEYMAP_PRESETS {
        let mut settings = Settings::default();
        crate::keymaps::select(&mut settings, keymap.id).unwrap();
        assert_eq!(opens(&settings, "c"), (keymap.id != "gimp").then_some(COLOR_QUICK_MENU_ID), "{}", keymap.id);
        assert_eq!(opens(&settings, "l"), Some(LAYERS_QUICK_MENU_ID), "{}", keymap.id);
    }

    let mut settings = Settings::default();
    settings.shortcuts.insert(CommandId::MergeDown.shortcut_id(), vec![shift("l")]);
    assert_eq!(opens(&settings, "l"), None);
    let menu = settings.effective_quick_menus().iter().find(|m| m.id == LAYERS_QUICK_MENU_ID).unwrap().clone();
    assert!(settings.quick_menu_openers(&menu, Platform::Gtk).is_empty());

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: LAYERS_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) },
    })
    .unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns, [vec![Panel::Layers]]);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: LAYERS_QUICK_MENU_ID } }).unwrap();
    assert_eq!(opens(&s.state.settings, "l"), None);
    assert_eq!(opens(&s.state.settings, "c"), Some(COLOR_QUICK_MENU_ID));
}

#[test]
fn saved_quick_menus_gain_neither_new_menus_nor_new_keys() {
    let mut saved = starter_quick_menu();
    saved.openers = None;
    let own = QuickMenu {
        id: 2,
        tabs: vec![QuickMenuTab { content: QuickMenuTabContent::Panel { panel: Panel::Color }, size: None }],
        openers: Some(Vec::new()),
        while_held: Vec::new(),
    };
    let settings = Settings { quick_menus: Some(vec![saved, own]), ..Settings::default() };
    assert_eq!(settings.effective_quick_menus().iter().map(|m| m.id).collect::<Vec<_>>(), [STARTER_QUICK_MENU_ID, 2]);
    assert!(settings.quick_menu_default_keys(2, Platform::Gtk).is_empty());
    let shift_c = KeyChord::new("c", Modifiers { shift: true, ..Modifiers::default() });
    assert_eq!(settings.quick_menu_for_key(&shift_c, Platform::Gtk), None);
}

#[test]
fn quick_menu_starter_default_openers_and_yield_rules() {
    let starter = starter_quick_menu();
    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    let upper = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };

    let default_settings = Settings::default();
    assert_eq!(
        default_settings.quick_menu_openers(&starter, Platform::Gtk),
        vec![y.clone(), QuickMenuOpener::RightClick, upper.clone()]
    );

    let mut csp = Settings::default();
    crate::keymaps::select(&mut csp, "clip-studio").unwrap();
    let csp_openers = csp.quick_menu_openers(&starter, Platform::Gtk);
    assert!(!csp_openers.contains(&QuickMenuOpener::RightClick));
    assert!(csp_openers.contains(&y));
    assert!(csp_openers.contains(&upper));

    let mut bound_y = Settings::default();
    bound_y.shortcuts.insert(CommandId::AddLayer.shortcut_id(), vec![KeyChord::new("y", Modifiers::default())]);
    assert!(!bound_y.quick_menu_openers(&starter, Platform::Gtk).contains(&y));

    let mut unbound_pen = Settings::default();
    unbound_pen.gestures.insert("pen.button.secondary".into(), String::new());
    assert!(!unbound_pen.quick_menu_openers(&starter, Platform::Gtk).contains(&upper));

    let mut per_tool_pen = Settings::default();
    crate::shortcut_page::set_pen_button(
        &mut per_tool_pen,
        Platform::Gtk,
        "pen.button.secondary",
        Some(ToolCategory::Retouching),
        "command.CloneSourceArm",
    )
    .unwrap();
    assert!(!per_tool_pen.quick_menu_openers(&starter, Platform::Gtk).contains(&upper));

    let mut no_right_rows = Settings::default();
    let mut holds = no_right_rows.default_hold_keys(Platform::Gtk);
    holds.retain(|h| h.key.key != crate::RIGHT_MOUSE_BUTTON);
    no_right_rows.hold_keys = Some(holds.clone());
    assert!(no_right_rows.quick_menu_openers(&starter, Platform::Gtk).contains(&QuickMenuOpener::RightClick));

    let mut modified_only_right = Settings::default();
    holds.push(HoldKey {
        key: KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers { command: false, shift: false, alt: true }),
        actions: std::collections::BTreeMap::from([(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id())]),
    });
    modified_only_right.hold_keys = Some(holds);
    assert!(!modified_only_right.quick_menu_openers(&starter, Platform::Gtk).contains(&QuickMenuOpener::RightClick));

    let mut empty_plain_right = Settings::default();
    let mut empty_holds = empty_plain_right.default_hold_keys(Platform::Gtk);
    for h in &mut empty_holds {
        if h.key == KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers::default()) {
            h.actions.clear();
        }
    }
    empty_plain_right.hold_keys = Some(empty_holds);
    assert!(!empty_plain_right.quick_menu_openers(&starter, Platform::Gtk).contains(&QuickMenuOpener::RightClick));
}

#[test]
fn quick_menu_openers_leave_out_buttons_the_platform_never_reports() {
    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    let f8 = QuickMenuOpener::Key { chord: KeyChord::new("f8", Modifiers::default()) };
    let upper = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
    let starter = |settings: &Settings| settings.effective_quick_menus()[0].clone();

    for platform in [Platform::Windows, Platform::Ios] {
        let mut settings = Settings::default();
        assert_eq!(settings.quick_menu_openers(&starter(&settings), platform), [y.clone(), QuickMenuOpener::RightClick]);
        settings
            .edit_quick_menu_openers(STARTER_QUICK_MENU_ID, platform, |openers| {
                openers.push(f8.clone());
                true
            })
            .unwrap();
        let edited = starter(&settings);
        assert_eq!(settings.quick_menu_openers(&edited, platform), [y.clone(), QuickMenuOpener::RightClick, f8.clone()]);
        assert!(settings.quick_menu_openers(&edited, Platform::Gtk).contains(&upper), "the saved button still works where it exists");
    }
}

#[test]
fn new_toolbar_leads_the_choices_for_a_new_quick_menu_and_a_new_tab() {
    let s = session(Platform::Gtk);
    let l = &s.state.localization;
    for menu in [None, Some(STARTER_QUICK_MENU_ID)] {
        let sections = s.state.settings.quick_menu_add_tab_sections(&s.state.workspace.layout, menu, l);
        let tabs: Vec<Vec<_>> = sections
            .iter()
            .map(|items| {
                items
                    .iter()
                    .map(|item| match item.action.as_ref().unwrap() {
                        UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab } } if menu.is_none() => tab.clone(),
                        UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: id, tab } } if Some(*id) == menu => tab.clone(),
                        other => panic!("unexpected choice {other:?}"),
                    })
                    .collect()
            })
            .collect();
        assert_eq!(tabs.len(), 4);
        assert_eq!(tabs[0][0], QuickMenuNewTab::NewToolbar);
        assert_eq!(tabs[0][1], QuickMenuNewTab::StarterToolbar);
        assert!(tabs[0][2..].iter().all(|tab| matches!(tab, QuickMenuNewTab::CopyToolbar { .. })));
        assert_eq!(sections[0][0].label, "New Toolbar");
        assert_eq!(sections[0][1].label, "Essentials");
        for section in &tabs[1..] {
            assert!(section.iter().all(|tab| matches!(tab, QuickMenuNewTab::Panel { .. })));
        }
        let panel_count: usize = tabs[1..].iter().map(Vec::len).sum();
        assert_eq!(panel_count, 17);
        for item in sections.iter().flatten() {
            let icon = item.icon.as_deref().unwrap_or_else(|| panic!("missing icon on {}", item.label));
            assert!(crate::icon_ships(icon), "{icon} on {} does not ship", item.label);
        }
    }
}

#[test]
fn quick_menu_list_rows_describe_tabs_real_columns_previews_and_accessible_labels() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    let view = s.preferences().unwrap();
    let starter = &view.quick_menus.menus[0];
    assert_eq!(starter.tabs.len(), 5);
    match &starter.tabs[0].preview {
        QuickMenuTabPreview::Toolbar { width, height, tiles } => {
            assert!(*width > 0.0 && *height > 0.0);
            let kinds: Vec<_> = tiles.iter().map(|t| t.kind).collect();
            assert_eq!(kinds, [
                QuickMenuPreviewTileKind::Icon { icon: "pencil" },
                QuickMenuPreviewTileKind::Icon { icon: "pen" },
                QuickMenuPreviewTileKind::Icon { icon: "oil-paint" },
                QuickMenuPreviewTileKind::Icon { icon: "flip-horizontal" },
                QuickMenuPreviewTileKind::Icon { icon: "eraser" },
                QuickMenuPreviewTileKind::Icon { icon: "ruler-symmetry" },
                QuickMenuPreviewTileKind::Icon { icon: "add-layer" },
                QuickMenuPreviewTileKind::Icon { icon: "layers" },
                QuickMenuPreviewTileKind::Icon { icon: "transform" },
            ]);
            assert!((tiles[0].bounds.y - tiles[2].bounds.y).abs() < 0.5, "row 0 has 3 tiles");
            assert!(tiles[3].bounds.y > tiles[0].bounds.y + tiles[0].bounds.height);
            assert!(tiles[6].bounds.y > tiles[3].bounds.y + tiles[3].bounds.height);
        }
        other => panic!("expected 3x3 starter preview, got {other:?}"),
    }
    assert_eq!(starter.tabs[1].preview, QuickMenuTabPreview::Panel { panel: Panel::Brushes });
    match &starter.tabs[2].preview {
        QuickMenuTabPreview::Toolbar { width, height, tiles } => {
            assert!(*width > 0.0 && *height > 0.0);
            assert_eq!(tiles.len(), 12);
        }
        other => panic!("expected 4x3 tools preview, got {other:?}"),
    }
    assert_eq!(starter.tabs[3].preview, QuickMenuTabPreview::Panel { panel: Panel::Color });
    assert_eq!(starter.tabs[4].preview, QuickMenuTabPreview::Panel { panel: Panel::Palettes });
    assert_eq!(starter.openers, ["Y", "Right button", "Pen button 2"]);
    assert_eq!(
        starter.accessible_label(&view.quick_menus.copy.opens_with, &view.quick_menus.copy.not_set),
        "Essentials, Tool Set, Tools, Color, Palettes. Opens with Y, Right button, Pen button 2"
    );

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::NewToolbar } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::CloseQuickMenu }).unwrap();
    let rows = s.preferences().unwrap().quick_menus.menus;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].tabs[0].preview, QuickMenuTabPreview::Panel { panel: Panel::Color });
    assert_eq!(rows[1].openers, ["Shift+C"]);
    assert_eq!(rows[2].tabs[0].preview, QuickMenuTabPreview::Panel { panel: Panel::Layers });
    assert_eq!(rows[2].openers, ["Shift+L"]);
    assert_eq!(rows[3].tabs[0].preview, QuickMenuTabPreview::Toolbar { width: 0.0, height: 0.0, tiles: vec![] });
    assert!(rows[3].openers.is_empty());
    assert_eq!(rows[3].accessible_label(&view.quick_menus.copy.opens_with, &view.quick_menus.copy.not_set), "New Toolbar. Not set");
}

#[test]
fn quick_menu_settings_decode_leniently_and_keep_1_0_15_compat() {
    let released = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/settings-complete.json");
    let raw_1015 = std::fs::read_to_string(released).unwrap();
    let restored = Settings::restore(&raw_1015);
    assert!(restored.quick_menus.is_none());
    assert_eq!(restored.effective_quick_menus().as_ref(), default_quick_menus());

    let empty = Settings::restore(r#"{"version":1,"quick_menus":[]}"#);
    assert_eq!(empty.quick_menus.as_deref(), Some(&[][..]));
    assert!(empty.effective_quick_menus().is_empty());

    let mixed = Settings::restore(r#"{
        "version": 1,
        "quick_menus": [
            "bad-item",
            {"id": 0, "tabs": [{"kind": "panel", "panel": "color"}]},
            {"id": 2, "tabs": [{"kind": "panel", "panel": "color"}, {"kind": "panel", "panel": "unknown_future"}, {"kind": "toolbar", "id": 9, "name": "Mine", "tiles": [{"id": 1, "control": {"kind": "color"}}, "bad-tile"]}], "openers": [{"kind": "right_click"}, {"kind": "gesture", "trigger": "future.tap"}]},
            {"id": 2, "tabs": [{"kind": "panel", "panel": "layers"}]},
            {"id": 3, "tabs": [{"kind": "toolbar", "id": 9, "name": "DupToolbarId", "tiles": []}]}
        ],
        "quick_menu_tabs": {
            "2": {"kind": "panel", "panel": "color"},
            "99": {"kind": "toolbar", "id": 0},
            "bad": {"kind": "panel", "panel": "layers"}
        }
    }"#);
    let menus = mixed.quick_menus.as_ref().unwrap();
    assert_eq!(menus.len(), 1);
    assert_eq!(menus[0].id, 2);
    assert_eq!(menus[0].tabs.len(), 2);
    assert_eq!(menus[0].openers.as_deref(), Some(&[QuickMenuOpener::RightClick][..]));
    assert_eq!(mixed.quick_menu_tabs.len(), 1);
    assert_eq!(mixed.quick_menu_tabs.get(&2), Some(&QuickMenuTabKey::Panel { panel: Panel::Color }));
}

#[test]
fn quick_menu_toolbar_projection_never_reaches_durable_layout_or_saved_workspaces() {
    let s = session(Platform::Gtk);
    assert!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID)).is_ok());
    let cloned = s.state.workspace.layout.clone();
    assert!(std::sync::Arc::ptr_eq(&s.state.workspace.layout.quick_menu_panels, &cloned.quick_menu_panels));

    let durable = s.durable_workspace();
    assert!(durable.layout.quick_menu_panels.is_empty());
    assert!(durable.layout.panel(Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID)).is_err());

    let mut fresh = DockLayout::default();
    fresh.adopt_runtime(&s.state.workspace.layout);
    assert!(std::sync::Arc::ptr_eq(&fresh.quick_menu_panels, &s.state.workspace.layout.quick_menu_panels));

    assert!(Panel::try_from("quick_menu_toolbar:1".to_string()).is_err());
    let mut polluted = DockLayout::default();
    polluted.panels.push(starter_quick_menu().tabs[0].panel_config(&Localizer::shared(UiLanguage::English)).unwrap());
    assert!(polluted.validate().is_err());
}

#[test]
fn quick_menu_unified_lookup_and_keymap_import_patch() {
    let mut s = session(Platform::Gtk);
    let english = Localizer::shared(UiLanguage::English);
    let y = KeyChord::new("y", Modifiers::default());
    assert!(s.state.settings.shortcut_definitions(Platform::Gtk, &english).iter().any(|(d, _)| d.id == quick_menu_action_id(1)));
    assert_eq!(s.state.settings.shortcut_match(&y, Platform::Gtk, Some(ToolCategory::Drawing)).unwrap().id, quick_menu_action_id(1));

    invoke(&mut s, CommandId::KeyboardShortcuts);
    let view = s.preferences().unwrap();
    assert!(view.shortcuts.iter().any(|r| r.id == quick_menu_action_id(1)));
    let upper_row = view.shortcut_page.triggers.iter().find(|t| t.id == "pen.button.secondary").unwrap();
    assert_eq!(upper_row.action, "Essentials");

    let target = CommandId::Brush.shortcut_id();
    record_shortcut(&mut s, &target, "y", false);
    assert_eq!(s.preferences().unwrap().capture.unwrap().conflict.as_deref(), Some("Essentials"));
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    assert_eq!(s.state.settings.quick_menu_for_key(&y, Platform::Gtk), None);

    preference(&mut s, PreferenceAction::OpenPenButtonPicker { trigger: "pen.button.secondary".into(), category: None });
    preference(&mut s, PreferenceAction::ChooseAction { id: CommandId::Undo.shortcut_id() });
    assert_eq!(s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk), None);

    let mut import_s = session(Platform::Gtk);
    import_s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    import_s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let exported = crate::keymaps::export(&import_s.state.settings);
    assert!(!exported.contains("quick_menu"));

    let keymap_json = serde_json::json!({
        "format": crate::keymaps::KEYMAP_FORMAT,
        "version": crate::keymaps::KEYMAP_VERSION,
        "shortcuts": { "command.AddLayer": [{"key": "y", "command": false, "shift": false, "alt": false}] },
        "gestures": { "pen.button.secondary": "command.Undo" }
    }).to_string();
    invoke(&mut import_s, CommandId::Settings);
    preference(&mut import_s, PreferenceAction::ImportKeymap { text: keymap_json });
    let preview = import_s.preferences().unwrap().keymap.import.unwrap();
    assert!(!preview.removed.is_empty() || !preview.changed.is_empty());
    preference(&mut import_s, PreferenceAction::ConfirmKeymapImport);
    assert_eq!(import_s.state.settings.theme, Some(Theme::Dark));
    assert_eq!(import_s.state.settings.effective_quick_menus().len(), 4);
    assert_eq!(import_s.state.settings.quick_menu_for_key(&y, Platform::Gtk), None);
    assert_eq!(import_s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk), None);
}

#[test]
fn quick_menu_tab_titles_never_widen_and_top_left_stays_fixed_across_tabs_and_phone() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) },
    }).unwrap();
    let drawer = s.state.customization.quick_menu.as_ref().unwrap().clone();
    let input = s.layout_resolve_input();
    let m0 = s.state.customization.drawer_measure(&drawer, &input, [1280.0, 800.0]).unwrap();
    assert_eq!(m0.placement.bounds.width, 5.0 * TAB_BAR_HEIGHT);
    let widths = [80.0, 80.0, 80.0, 40.0, 80.0].map(|w| PANEL_CONTROL_METRICS.tab_widths(w));
    let p0_tabs = quick_menu_tab_presentations(m0.placement.bounds.width, &widths, 0);
    assert!(p0_tabs.iter().all(|p| p.show_icon && !p.show_name));
    let p0 = m0.placement(&[200.0]).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color, top_left: Some([p0.bounds.x, p0.bounds.y]) },
    }).unwrap();
    let color_drawer = s.state.customization.quick_menu.as_ref().unwrap().clone();
    let m1 = s.state.customization.drawer_measure(&color_drawer, &s.layout_resolve_input(), [1280.0, 800.0]).unwrap();
    assert!(m1.placement.bounds.width > m0.placement.bounds.width);
    let p1_tabs = quick_menu_tab_presentations(m1.placement.bounds.width, &widths, 3);
    assert!(p1_tabs[3].show_name);
    let p1 = m1.placement(&[420.0]).unwrap();
    assert!((p1.bounds.x - p0.bounds.x).abs() < 0.01);
    assert!((p1.bounds.y - p0.bounds.y).abs() < 0.01);

    let mut phone = session(Platform::Android);
    phone.set_viewport([390.0, 844.0], [390, 844]).unwrap();
    phone.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([195.0, 420.0]) },
    }).unwrap();
    let pd = phone.state.customization.quick_menu.as_ref().unwrap().clone();
    let pm = phone.state.customization.drawer_measure(&pd, &phone.layout_resolve_input(), [390.0, 844.0]).unwrap();
    let pp = pm.placement(&[200.0]).unwrap();
    assert!(pp.bounds.width <= 390.0 && pp.bounds.x >= 0.0 && pp.bounds.y >= 0.0);
}

#[test]
fn quick_menu_right_click_toggles_only_on_unmoved_release_and_preserves_pan_and_modifiers() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let down = |s: &mut UiSession<Recorder>, pos: [f32; 2]| {
        s.input(UiInput::Pointer { id: 1, phase: ContactPhase::Down, kind: PointerKind::Mouse, button: PointerButton::Secondary, position: pos, time_ns: 10 }).unwrap()
    };
    let move_to = |s: &mut UiSession<Recorder>, pos: [f32; 2]| {
        s.input(UiInput::Pointer { id: 1, phase: ContactPhase::Move, kind: PointerKind::Mouse, button: PointerButton::Secondary, position: pos, time_ns: 20 }).unwrap()
    };
    let up = |s: &mut UiSession<Recorder>, pos: [f32; 2]| {
        s.input(UiInput::Pointer { id: 1, phase: ContactPhase::Up, kind: PointerKind::Mouse, button: PointerButton::Secondary, position: pos, time_ns: 30 }).unwrap()
    };

    down(&mut s, [400.0, 300.0]);
    assert!(s.state.customization.quick_menu.is_none());
    up(&mut s, [401.0, 300.0]);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);

    down(&mut s, [400.0, 300.0]);
    up(&mut s, [400.0, 300.0]);
    assert!(s.state.customization.quick_menu.is_none(), "second unmoved right-click toggles closed");

    let cam_before = s.state.camera.translation;
    down(&mut s, [400.0, 300.0]);
    move_to(&mut s, [520.0, 340.0]);
    up(&mut s, [520.0, 340.0]);
    assert!(s.state.customization.quick_menu.is_none(), "dragged right-click pans and never opens menu");
    assert_ne!(s.state.camera.translation, cam_before);

    s.input(UiInput::Key { key: "Alt".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers { alt: true, ..Default::default() }, editing: false, divider: None }).unwrap();
    down(&mut s, [400.0, 300.0]);
    up(&mut s, [400.0, 300.0]);
    assert!(s.state.customization.quick_menu.is_none(), "Alt+right-click must not open menu");
    s.input(UiInput::Key { key: "Alt".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();

    crate::keymaps::select(&mut s.state.settings, "clip-studio").unwrap();
    down(&mut s, [400.0, 300.0]);
    up(&mut s, [400.0, 300.0]);
    assert!(s.state.customization.quick_menu.is_none(), "Clip Studio Style has no right-click opener");
}

#[test]
fn quick_menu_finger_tap_midpoint_and_outside_pen_vs_mouse_rules() {
    let mut s = session(Platform::Android);
    s.set_viewport([1000.0, 800.0], [1000, 800]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() },
            replace: true,
        },
    }).unwrap();

    let touch = |s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pos: [f32; 2], time_ns: u64| {
        s.input(UiInput::Pointer { id, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position: pos, time_ns }).unwrap()
    };
    touch(&mut s, 1, ContactPhase::Down, [200.0, 300.0], 1_000_000);
    touch(&mut s, 2, ContactPhase::Down, [400.0, 300.0], 5_000_000);
    touch(&mut s, 1, ContactPhase::Up, [200.0, 300.0], 40_000_000);
    touch(&mut s, 2, ContactPhase::Up, [400.0, 300.0], 45_000_000);
    let qm = s.state.customization.quick_menu.as_ref().expect("two-finger tap opens menu").quick_menu.as_ref().unwrap();
    assert_eq!(qm.origin, [300.0, 300.0]);

    touch(&mut s, 3, ContactPhase::Down, [200.0, 300.0], 300_000_000);
    touch(&mut s, 4, ContactPhase::Down, [400.0, 300.0], 305_000_000);
    touch(&mut s, 3, ContactPhase::Up, [200.0, 300.0], 340_000_000);
    touch(&mut s, 4, ContactPhase::Up, [400.0, 300.0], 345_000_000);
    assert!(s.state.customization.quick_menu.is_none(), "second two-finger tap closes without reopening");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) } }).unwrap();
    let plan = contact_gestures::CanvasSurfacePlan::from_entries(&crate::session::surfaces::entries_of(s.open_surfaces()), &[]).unwrap();
    assert!(plan.mouse.blocks_target && plan.touch.blocks_target && !plan.pen.blocks_target);
    s.close_surfaces(&plan.mouse.surface_down).unwrap();
    assert!(s.state.customization.quick_menu.is_none());

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) } }).unwrap();
    let plan = contact_gestures::CanvasSurfacePlan::from_entries(&crate::session::surfaces::entries_of(s.open_surfaces()), &[]).unwrap();
    assert!(!plan.pen.surface_down.is_empty() && plan.pen.surface_up.is_empty());
    let pen_out = s.input_with_dismiss(
        UiInput::Pointer { id: 11, phase: ContactPhase::Down, kind: PointerKind::Pen, button: PointerButton::Primary, position: [50.0, 50.0], time_ns: 500_000_000 },
        &plan.pen.surface_down,
    ).unwrap();
    assert!(pen_out.paint, "pen stroke outside quick menu paints at once");
    assert!(s.state.customization.quick_menu.is_none());
}

#[test]
fn quick_menu_resize_uses_shared_bounds_saves_once_and_cancel_blur_rotation_restore() {
    let vp = [1280.0, 800.0];
    let mut s = session(Platform::Gtk);
    s.set_viewport(vp, [1280, 800]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 360.0]) },
    }).unwrap();
    let saves_count = |s: &UiSession<Recorder>| {
        s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count()
    };
    let mut base_saves = saves_count(&s);

    let ctx_before = s.state.settings.quick_menu_context_menu(
        &s.state.workspace.layout,
        ContextTarget::Panel { panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID) },
        &s.state.localization,
    ).unwrap().unwrap();
    assert!(!ctx_before.sections.iter().flatten().any(|i| matches!(
        i.action,
        Some(UiAction::QuickMenu { action: QuickMenuAction::SetTabSize { size: None, .. } })
    )));

    let start = s.quick_menu_current_bounds(vp).unwrap();
    let durable_before = s.durable_workspace().layout;
    let corner = [start.x + start.width, start.y + start.height];
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Down, position: corner, viewport: vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Move, position: [corner[0] + 120.0, corner[1] + 90.0], viewport: vp },
    }).unwrap();
    assert_eq!(saves_count(&s), base_saves);
    let live = s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().tab_size.unwrap();
    assert!((live[0] - (start.width + 120.0)).abs() < 1.0 && (live[1] - (start.height + 90.0)).abs() < 1.0);

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Up, position: [corner[0] + 120.0, corner[1] + 90.0], viewport: vp },
    }).unwrap();
    assert_eq!(saves_count(&s), base_saves + 1);
    base_saves = saves_count(&s);
    assert!(s.state.notice.is_none());
    assert_eq!(s.durable_workspace().layout, durable_before);
    let saved_size = s.state.settings.effective_quick_menus()[0].tabs[0].size.unwrap();
    assert!((saved_size[0] - (start.width + 120.0)).abs() < 1.0);

    let ctx_after = s.state.settings.quick_menu_context_menu(
        &s.state.workspace.layout,
        ContextTarget::Panel { panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID) },
        &s.state.localization,
    ).unwrap().unwrap();
    assert!(ctx_after.sections.iter().flatten().any(|i| matches!(
        i.action,
        Some(UiAction::QuickMenu { action: QuickMenuAction::SetTabSize { size: None, .. } })
    )));

    let resized_bounds = s.quick_menu_current_bounds(vp).unwrap();
    for cancel_kind in [0u8, 1, 2] {
        let p0 = [resized_bounds.x + resized_bounds.width, resized_bounds.y + resized_bounds.height];
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Down, position: p0, viewport: vp },
        }).unwrap();
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Move, position: [p0[0] + 80.0, p0[1] + 60.0], viewport: vp },
        }).unwrap();
        match cancel_kind {
            0 => {
                s.dispatch(UiAction::QuickMenu {
                    action: QuickMenuAction::Resize { edge: ResizeEdge::BottomRight, phase: ContactPhase::Cancel, position: p0, viewport: vp },
                }).unwrap();
            }
            1 => {
                let _ = s.input(UiInput::Blur).unwrap();
            }
            _ => {
                s.set_viewport_rotated([800.0, 1280.0], [800, 1280], 1).unwrap();
                s.set_viewport_rotated(vp, [1280, 800], 3).unwrap();
            }
        }
        assert_eq!(saves_count(&s), base_saves);
        let restored = s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().tab_size;
        assert_eq!(restored, Some(saved_size), "cancel_kind={cancel_kind}");
    }

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize {
            menu: STARTER_QUICK_MENU_ID,
            tab: QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID },
            size: Some([4000.0, 4000.0]),
        },
    }).unwrap();
    base_saves = saves_count(&s);
    let drawer = s.state.customization.quick_menu.as_ref().unwrap().clone();
    let fitted = s.state.customization.drawer_measure(&drawer, &s.layout_resolve_input(), vp).unwrap().placement(&[4000.0]).unwrap();
    assert!(fitted.bounds.width <= vp[0] && fitted.bounds.height <= vp[1]);
    assert_eq!(s.state.settings.effective_quick_menus()[0].tabs[0].size, Some([4000.0, 4000.0]));
    assert_eq!(saves_count(&s), base_saves);

    let docked_before = s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tile_style;
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetToolbarStyle {
            menu: STARTER_QUICK_MENU_ID,
            toolbar: STARTER_QUICK_MENU_TOOLBAR_ID,
            style: TileStyle::Large,
        },
    }).unwrap();
    assert_eq!(s.state.settings.effective_quick_menus()[0].tabs[0].size, None);
    assert_eq!(s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tile_style, docked_before);
}

#[test]
fn quick_menu_drag_from_outside_copies_and_rolls_back_dock_and_bubbles() {
    let vp = [1440.0, 900.0];
    let mut s = session(Platform::Gtk);
    s.set_viewport(vp, [1440, 900]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([720.0, 450.0]) },
    }).unwrap();
    let saves_count = |s: &UiSession<Recorder>| {
        s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count()
    };
    let qm_bounds = s.quick_menu_current_bounds(vp).unwrap();
    let qm_body_center = [qm_bounds.x + qm_bounds.width * 0.5, qm_bounds.y + TAB_BAR_HEIGHT + 40.0];
    let qm_tab_center = [qm_bounds.x + 20.0, qm_bounds.y + 18.0];

    let layout_before = s.durable_workspace().layout;
    let resolved = s.layout(vp);
    let tb_group = resolved.groups.iter().find(|g| g.active == Panel::Toolbar && g.tiles.is_some()).unwrap();
    let tb_tile = s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles()[0].clone();
    let tb_tile_pos = [
        tb_group.body().x + tb_group.tiles.as_ref().unwrap().tiles[0].x + 10.0,
        tb_group.body().y + tb_group.tiles.as_ref().unwrap().tiles[0].y + 10.0,
    ];
    let item = DockItem::Tile { panel: Panel::Toolbar, tile: tb_tile.id };
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: tb_tile_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Chrome }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: qm_body_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    let overlay = s.state.customization.quick_menu_drag.as_ref().expect("drop overlay over quick menu");
    assert!(overlay.copy && overlay.drop_hint.is_some());
    assert!(s.workspace_update().drag.unwrap().drop_hint.is_none());
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: qm_body_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert_eq!(s.durable_workspace().layout, layout_before);
    assert!(!s.workspace_history.can_undo());
    assert!(s.state.notice.is_none());
    let QuickMenuTabContent::Toolbar { tiles, .. } = &s.state.settings.effective_quick_menus()[0].tabs[0].content else { unreachable!() };
    assert_eq!(tiles.len(), 10);
    assert!(tiles.iter().any(|t| t.control == tb_tile.control));

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragControl { control: ToolbarControl::Command { command: CommandId::FlipVertical }, phase: ContactPhase::Down, position: [40.0, 40.0], viewport: vp, drop_under: DropSurface::Chrome },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragControl { control: ToolbarControl::Command { command: CommandId::FlipVertical }, phase: ContactPhase::Move, position: [100.0, 100.0], viewport: vp, drop_under: DropSurface::Canvas },
    }).unwrap();
    assert!(s.state.customization.quick_menu_drag.is_none());
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragControl { control: ToolbarControl::Command { command: CommandId::FlipVertical }, phase: ContactPhase::Up, position: [100.0, 100.0], viewport: vp, drop_under: DropSurface::Canvas },
    }).unwrap();
    let QuickMenuTabContent::Toolbar { tiles, .. } = &s.state.settings.effective_quick_menus()[0].tabs[0].content else { unreachable!() };
    assert_eq!(tiles.len(), 10);

    let brush_grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Airbrush as u32 } };
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: brush_grab, phase: ContactPhase::Down, position: [300.0, 300.0], viewport: vp, velocity: None, drop_under: DropSurface::Canvas } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: brush_grab, phase: ContactPhase::Move, position: qm_body_center, viewport: vp, velocity: None, drop_under: DropSurface::QuickMenu } }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.copy && d.drop_hint.is_some()));
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: brush_grab, phase: ContactPhase::Up, position: qm_body_center, viewport: vp, velocity: None, drop_under: DropSurface::QuickMenu } }).unwrap();
    assert!(s.state.workspace.layout.bubbles.bubbles.is_empty());
    assert!(!s.workspace_history.can_undo());
    let QuickMenuTabContent::Toolbar { tiles, .. } = &s.state.settings.effective_quick_menus()[0].tabs[0].content else { unreachable!() };
    assert_eq!(tiles.len(), 11);

    let medium_grab = BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: ToolGroup::Pen } };
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: medium_grab, phase: ContactPhase::Down, position: [300.0, 300.0], viewport: vp, velocity: None, drop_under: DropSurface::Canvas } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: medium_grab, phase: ContactPhase::Move, position: qm_body_center, viewport: vp, velocity: None, drop_under: DropSurface::QuickMenu } }).unwrap();
    assert!(s.state.customization.quick_menu_drag.is_none());
    s.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: medium_grab, phase: ContactPhase::Cancel, position: qm_body_center, viewport: vp, velocity: None, drop_under: DropSurface::Canvas } }).unwrap();

    let layers_group = s.layout(vp).groups.into_iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap();
    let layers_pos = [layers_group.bounds.x + 20.0, layers_group.bounds.y + 18.0];
    let layers_item = DockItem::Panel { panel: Panel::Layers };
    s.dispatch(UiAction::DragWorkspace { item: layers_item, phase: ContactPhase::Down, position: layers_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Chrome }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item: layers_item, phase: ContactPhase::Move, position: qm_tab_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.copy && d.drop_hint.is_some()));
    s.dispatch(UiAction::DragWorkspace { item: layers_item, phase: ContactPhase::Up, position: qm_tab_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert_eq!(s.durable_workspace().layout, layout_before);
    assert!(!s.workspace_history.can_undo());
    assert_eq!(s.state.settings.effective_quick_menus()[0].tabs.len(), 6);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().tabs.as_ref().unwrap().active, Panel::Layers);

    let base_saves = saves_count(&s);
    let brushes_group = s.layout(vp).groups.into_iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap();
    let brushes_pos = [brushes_group.bounds.x + 20.0, brushes_group.bounds.y + 18.0];
    let brushes_item = DockItem::Panel { panel: Panel::Brushes };
    let qm_now = s.quick_menu_current_bounds(vp).unwrap();
    s.dispatch(UiAction::DragWorkspace { item: brushes_item, phase: ContactPhase::Down, position: brushes_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Chrome }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item: brushes_item, phase: ContactPhase::Move, position: [qm_now.x + 20.0, qm_now.y + 18.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| !d.copy));
    s.dispatch(UiAction::DragWorkspace { item: brushes_item, phase: ContactPhase::Up, position: [qm_now.x + 20.0, qm_now.y + 18.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert_eq!(s.state.settings.effective_quick_menus()[0].tabs.len(), 6);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().tabs.as_ref().unwrap().active, Panel::Brushes);
    assert_eq!(saves_count(&s), base_saves);

    let multi = s.layout(vp).groups.into_iter().find(|g| g.panels.len() > 1).unwrap();
    let multi_pos = [multi.bounds.x + 20.0, multi.bounds.y + 18.0];
    let multi_item = DockItem::Group { group: multi.id };
    s.dispatch(UiAction::DragWorkspace { item: multi_item, phase: ContactPhase::Down, position: multi_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Chrome }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item: multi_item, phase: ContactPhase::Move, position: [qm_now.x + 20.0, qm_now.y + 18.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.is_none());
    s.dispatch(UiAction::DragWorkspace { item: multi_item, phase: ContactPhase::Cancel, position: [qm_now.x + 20.0, qm_now.y + 18.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();

    let mut s2 = session(Platform::Gtk);
    s2.set_viewport(vp, [1440, 900]).unwrap();
    s2.dispatch(UiAction::MovePanel { panel: Panel::Brushes, target: DockTarget::Float { position: [420.0, 260.0] }, viewport: vp }).unwrap();
    let col_group = s2.layout(vp).groups.into_iter().find(|g| !g.floating && g.panels.contains(&Panel::Layers)).unwrap();
    let col_id = s2.state.workspace.layout.column_for_group(col_group.id).unwrap();
    s2.mutate_session(|m| { m.workspace.layout.column_stack_mut(col_id).drawers = true; }).unwrap();
    s2.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: col_group.id, collapsed: true } }).unwrap();
    s2.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: col_group.id, panel: Panel::Layers } }).unwrap();
    let bubble_grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Pencil as u32 } };
    s2.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: bubble_grab, phase: ContactPhase::Down, position: [540.0, 500.0], viewport: vp, velocity: None, drop_under: DropSurface::Canvas } }).unwrap();
    s2.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: bubble_grab, phase: ContactPhase::Up, position: [540.0, 500.0], viewport: vp, velocity: None, drop_under: DropSurface::Canvas } }).unwrap();
    s2.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([760.0, 440.0]) },
    }).unwrap();
    let qm2 = s2.quick_menu_current_bounds(vp).unwrap();
    let col_drawer_bounds = s2.state.customization.column_drawers[0]
        .placement(&s2.state.workspace.layout, vp, &[400.0])
        .unwrap()
        .bounds;
    s2.dispatch(UiAction::MeasureColumnDrawers {
        measurements: vec![ColumnDrawerMeasurement { group: col_group.id, bounds: col_drawer_bounds }],
    }).unwrap();
    let durable_before = s2.durable_workspace().layout;
    let bubbles_before = s2.state.workspace.layout.bubbles.clone();
    let column_drawers_before = s2.state.customization.column_drawers.clone();
    let undo_before = s2.command(CommandId::UndoWorkspace).label;
    let drag_start = [col_drawer_bounds.x + 20.0, col_drawer_bounds.y + 18.0];
    let drop_at = [qm2.x + 24.0, qm2.y + 18.0];
    let panel_item = DockItem::Panel { panel: Panel::Layers };
    s2.dispatch(UiAction::DragWorkspace { item: panel_item, phase: ContactPhase::Down, position: drag_start, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Chrome }).unwrap();
    s2.dispatch(UiAction::DragWorkspace { item: panel_item, phase: ContactPhase::Move, position: drop_at, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    s2.dispatch(UiAction::DragWorkspace { item: panel_item, phase: ContactPhase::Up, position: drop_at, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert_eq!(s2.durable_workspace().layout, durable_before);
    assert_eq!(s2.state.workspace.layout.bubbles, bubbles_before);
    assert_eq!(s2.state.customization.column_drawers.len(), column_drawers_before.len());
    assert_eq!(s2.command(CommandId::UndoWorkspace).label, undo_before);
    assert!(s2.state.settings.effective_quick_menus()[0].tab_for_panel(Panel::Layers).is_some());
    invoke(&mut s2, CommandId::UndoWorkspace);
    assert!(s2.state.workspace.layout.bubbles.bubbles.is_empty());

    let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
    s2.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open {
            menu: STARTER_QUICK_MENU_ID,
            tab: Some(QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID }),
            origin: Some([760.0, 440.0]),
        },
    }).unwrap();
    let qm2 = s2.quick_menu_current_bounds(vp).unwrap();
    let tiles_before = s2.state.workspace.layout.panel(qm_panel).unwrap().tiles().len();
    let first_grab = BubbleGrab::Tile { panel: Panel::Toolbar, tile: s2.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles()[0].id };
    let other_grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Airbrush as u32 } };
    let inside_body = [qm2.x + 24.0, qm2.y + TAB_BAR_HEIGHT + 24.0];
    s2.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: first_grab, phase: ContactPhase::Down, position: [40.0, 200.0], viewport: vp, velocity: None, drop_under: DropSurface::Chrome } }).unwrap();
    s2.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: other_grab, phase: ContactPhase::Up, position: inside_body, viewport: vp, velocity: None, drop_under: DropSurface::QuickMenu } }).unwrap();
    assert_eq!(s2.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), tiles_before);
    s2.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: first_grab, phase: ContactPhase::Up, position: inside_body, viewport: vp, velocity: None, drop_under: DropSurface::QuickMenu } }).unwrap();
    assert_eq!(s2.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), tiles_before + 1);
}

#[test]
fn quick_menu_inside_drag_move_cross_tab_copy_tab_reorder_bin_and_canvas_tear_off() {
    let vp = [1440.0, 900.0];
    let mut s = session(Platform::Gtk);
    s.set_viewport(vp, [1440, 900]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([720.0, 420.0]) },
    }).unwrap();
    let qm_bounds = s.quick_menu_current_bounds(vp).unwrap();
    let tab_widths = [84.0_f32, 36.0, 36.0, 36.0, 36.0];
    let mut tab_x = qm_bounds.x;
    let tab_bounds: Vec<Bounds> = tab_widths
        .iter()
        .map(|&width| {
            let b = Bounds { x: tab_x, y: qm_bounds.y, width, height: TAB_BAR_HEIGHT };
            tab_x += width;
            b
        })
        .collect();
    let tab_rects = tab_bounds.clone();
    let widened = Bounds { width: tab_widths.iter().sum(), ..qm_bounds };
    let _ = s.input(UiInput::Chrome {
        event: ChromeEvent::Refresh,
        facts: ChromeFacts { quick_menu: Some(widened), quick_menu_tabs: tab_rects.clone(), ..Default::default() },
        viewport: vp,
    }).unwrap();
    let qm_bounds = widened;
    let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
    let tools_panel = Panel::QuickMenuToolbar(STARTER_TOOLS_TOOLBAR_ID);

    let first_tile = s.state.workspace.layout.panel(qm_panel).unwrap().tiles()[0].clone();
    let item = DockItem::Tile { panel: qm_panel, tile: first_tile.id };
    let start_pos = [qm_bounds.x + 24.0, qm_bounds.y + TAB_BAR_HEIGHT + 24.0];
    let end_pos = [qm_bounds.x + qm_bounds.width - 12.0, qm_bounds.y + qm_bounds.height - 12.0];
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: start_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    let bin = s.state.customization.quick_menu_drag.as_ref().and_then(|d| d.bin).expect("bin shown for menu tile");
    assert!(bin.y > qm_bounds.y + qm_bounds.height);
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| !d.copy && d.drop_hint.is_some()));
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(!s.workspace_history.can_undo());
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().last().unwrap().id, first_tile.id);

    let _ = s.input(UiInput::Chrome {
        event: ChromeEvent::Refresh,
        facts: ChromeFacts { quick_menu: Some(qm_bounds), quick_menu_tabs: tab_rects.clone(), ..Default::default() },
        viewport: vp,
    }).unwrap();
    let tools_tab_pos = [tab_bounds[2].x + tab_bounds[2].width * 0.5, tab_bounds[2].y + 18.0];
    let color_tab_pos = [tab_bounds[3].x + tab_bounds[3].width * 0.5, tab_bounds[3].y + 18.0];
    let tools_before = s.state.workspace.layout.panel(tools_panel).unwrap().tiles().len();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: color_tab_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.hovered_tab.is_none() && d.drop_hint.is_none()));
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: tools_tab_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.copy && d.hovered_tab == Some(tools_panel)));
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: tools_tab_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(tools_panel).unwrap().tiles().len(), tools_before + 1);
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), 9);

    let near_canvas = [qm_bounds.x - 30.0, qm_bounds.y + 60.0];
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: near_canvas, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: near_canvas, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), 9);
    assert!(s.state.workspace.layout.bubbles.bubbles.is_empty());

    let far_canvas = [qm_bounds.x - 160.0, qm_bounds.y + 60.0];
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: far_canvas, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: far_canvas, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), 9);
    assert_eq!(s.state.workspace.layout.bubbles.bubbles.len(), 1);

    let _ = s.input(UiInput::Chrome {
        event: ChromeEvent::Refresh,
        facts: ChromeFacts { quick_menu: Some(qm_bounds), quick_menu_tabs: tab_rects.clone(), ..Default::default() },
        viewport: vp,
    }).unwrap();
    let bin_center = [bin.x + bin.width * 0.5, bin.y + bin.height * 0.5];
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: end_pos, viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Move, position: bin_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.bin_hovered));
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Up, position: bin_center, viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), 8);
    let undo_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: undo_id, accept: true, action: None }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(qm_panel).unwrap().tiles().len(), 9);

    let _ = s.input(UiInput::Chrome {
        event: ChromeEvent::Refresh,
        facts: ChromeFacts { quick_menu: Some(qm_bounds), quick_menu_tabs: tab_rects.clone(), ..Default::default() },
        viewport: vp,
    }).unwrap();
    let tab_press = [tab_bounds[0].x + 18.0, tab_bounds[0].y + 18.0];
    let tab_drop = [tab_bounds[4].x + tab_bounds[4].width - 4.0, tab_bounds[4].y + 18.0];
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragTab { menu: STARTER_QUICK_MENU_ID, panel: qm_panel, phase: ContactPhase::Down, position: tab_press, viewport: vp, clip: None },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragTab { menu: STARTER_QUICK_MENU_ID, panel: qm_panel, phase: ContactPhase::Move, position: tab_drop, viewport: vp, clip: None },
    }).unwrap();
    assert!(s.state.customization.quick_menu_drag.as_ref().is_some_and(|d| d.tab.is_some() && d.bin.is_some()));
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragTab { menu: STARTER_QUICK_MENU_ID, panel: qm_panel, phase: ContactPhase::Up, position: tab_drop, viewport: vp, clip: None },
    }).unwrap();
    assert_eq!(s.state.settings.effective_quick_menus()[0].tabs.last().unwrap().panel(), qm_panel);

    let _ = s.input(UiInput::Chrome {
        event: ChromeEvent::Refresh,
        facts: ChromeFacts { quick_menu: Some(qm_bounds), quick_menu_tabs: tab_rects.clone(), ..Default::default() },
        viewport: vp,
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::DragTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Palettes, phase: ContactPhase::Down, position: [tab_bounds[3].x + 10.0, tab_bounds[3].y + 18.0], viewport: vp, clip: None },
    }).unwrap();
    let esc = s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(esc.handled);
    assert!(s.state.customization.quick_menu.is_some());
    assert!(s.state.customization.quick_menu_drag.is_none());

    let near_bottom = [720.0, vp[1] - 40.0];
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID }), origin: Some(near_bottom) },
    }).unwrap();
    let bottom_bounds = s.quick_menu_current_bounds(vp).unwrap();
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Down, position: [bottom_bounds.x + 24.0, bottom_bounds.y + 50.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::QuickMenu }).unwrap();
    let bin_above = s.state.customization.quick_menu_drag.as_ref().and_then(|d| d.bin).expect("bin moves above when no room below");
    assert!(bin_above.y + bin_above.height < bottom_bounds.y);
    s.dispatch(UiAction::DragWorkspace { item, phase: ContactPhase::Cancel, position: [bottom_bounds.x + 24.0, bottom_bounds.y + 50.0], viewport: vp, tabs: Default::default(), drop_under: DropSurface::Canvas }).unwrap();
}

#[test]
fn quick_menu_toggle_repeats_child_drawer_and_escape_order() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.as_ref().is_some_and(|d| d.quick_menu.as_ref().is_some_and(|q| q.opened_by_keyboard)));

    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: true, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "key repeats are ignored");

    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "key release leaves quick menu open");

    let layers_tile = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().iter().find(|t| t.control == ToolbarControl::Panel { panel: Panel::Layers }).unwrap().id;
    s.dispatch(UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(1), tile: layers_tile }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "Layers tile keeps quick menu open");
    assert!(s.state.customization.drawer.is_some(), "Layers tile opens child drawer");

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.customization.drawer.is_none(), "first Escape closes child drawer");
    assert!(s.state.customization.quick_menu.is_some(), "first Escape keeps quick menu open");

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.customization.quick_menu.is_none(), "second Escape closes quick menu");

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true , position: None }).unwrap();
    assert!(s.state.customization.quick_menu.as_ref().is_some_and(|d| d.quick_menu.as_ref().is_some_and(|q| !q.opened_by_keyboard)));
    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: false , position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "pen button release leaves quick menu open");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color, top_left: None } }).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true , position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none(), "second pen button press closes menu even on another tab");
    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: false , position: None }).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Palettes }), origin: None },
    }).unwrap();
    s.quick_menu.last_tabs.insert(STARTER_QUICK_MENU_ID, QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID });
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none(), "second key press closes menu even when active tab differs from default tab");
}

#[test]
fn quick_menu_pick_to_close_last_tab_persistence_and_editing_undo() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let saves = |s: &UiSession<Recorder>| s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count();

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    let saves_after_open = saves(&s);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Brushes, top_left: None } }).unwrap();
    assert_eq!(saves(&s), saves_after_open, "switching tabs does not save until close");

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    assert!(s.state.customization.quick_menu.is_none(), "picking a brush closes quick menu once");
    assert_eq!(saves(&s), saves_after_open + 1, "closing on a different tab saves once");
    assert_eq!(s.state.settings.quick_menu_tabs.get(&STARTER_QUICK_MENU_ID), Some(&QuickMenuTabKey::Panel { panel: Panel::Brushes }));

    let saved_json = serde_json::to_string(&s.state.settings).unwrap();
    let mut restarted = session(Platform::Gtk);
    restarted.dispatch(UiAction::RestoreSettings { settings: Box::new(Settings::restore(&saved_json)) }).unwrap();
    restarted.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    assert_eq!(restarted.state.customization.quick_menu.as_ref().unwrap().columns, vec![vec![Panel::Brushes]]);
    let saves_before_same_close = saves(&restarted);
    restarted.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    assert_eq!(saves(&restarted), saves_before_same_close, "closing on the same tab does not save");

    let ws_menu = s.context_menu(ContextTarget::Panel { panel: Panel::Toolbar }).unwrap();
    let add_to = ws_menu.sections.iter().flatten().find(|i| i.label == "Add to Quick Menu").expect("Add to Quick Menu submenu");
    assert!(add_to.sections[0][0].label.contains("Essentials, Tool Set, Tools, Color, Palettes"));
    assert!(!add_to.sections[0][0].hint.is_empty());

    s.dispatch(add_to.sections[0][0].action.clone().unwrap()).unwrap();
    let menus = s.state.settings.effective_quick_menus();
    let copied = menus[0].tabs.last().unwrap();
    match &copied.content {
        QuickMenuTabContent::Toolbar { tile_style, tiles, .. } => {
            assert_eq!(*tile_style, TileStyle::Medium, "Small Tiles become Medium on copy");
            assert!(!tiles.is_empty());
        }
        other => panic!("expected copied toolbar, got {other:?}"),
    }

    let tile_menu = s.context_menu(ContextTarget::Tile { panel: Panel::QuickMenuToolbar(1), tile: 1 }).unwrap();
    let small_item = tile_menu.sections.iter().flatten().find(|i| matches!(i.action, Some(UiAction::QuickMenu { action: QuickMenuAction::SetToolbarStyle { style: TileStyle::Small, .. } }))).unwrap();
    assert!(small_item.keep_open(), "tile style keeps menu open");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuTabKey::Toolbar { id: 1 }, size: Some([300.0, 300.0]) },
    }).unwrap();
    s.dispatch(small_item.action.clone().unwrap()).unwrap();
    assert_eq!(s.state.settings.quick_menus.as_ref().unwrap()[0].tabs[0].size, None, "style change drops custom size");

    let ws_rev_before = s.workspace_history.generation();
    s.dispatch(UiAction::Customize { action: CustomizationAction::InsertTools { panel: Panel::QuickMenuToolbar(1), before: None } }).unwrap();
    let picker_id = s.state.customization.picker.as_ref().unwrap().id;
    s.dispatch(UiAction::Customize { action: CustomizationAction::PickerSelect { id: picker_id, control: ToolbarControl::SwapColors, selected: true } }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmTools { id: picker_id } }).unwrap();
    assert_eq!(s.workspace_history.generation(), ws_rev_before, "quick menu tool edits never touch workspace layout history");
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 10);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 1 } }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 9);
    let notice = s.state.notice.clone().expect("undo notice after tile removal");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 10);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    assert!(s.state.customization.quick_menu.is_none(), "deleting open menu closes it");
    let del_notice = s.state.notice.clone().expect("undo notice after menu delete");
    s.dispatch(UiAction::Notice { id: del_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.state.settings.has_starter_quick_menu());

    s.set_localization(Localizer::shared(UiLanguage::Japanese));
    let jp_title = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().title_localized(&s.state.localization);
    assert!(!jp_title.is_empty());
}

#[test]
fn quick_menu_undo_puts_back_only_the_removed_item_across_preference_edits_and_reloads() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();

    let first_tile_control = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles()[0].control;
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 1 } }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 8);
    let notice = s.state.notice.clone().expect("tile undo notice");

    let new_key = KeyChord::new("j", Modifiers::default());
    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, "command.Brush", "j", false);
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    s.dispatch(UiAction::CloseSettings).unwrap();
    assert!(s.state.settings.keys("command.Brush").contains(&new_key));

    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    let tiles = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles();
    assert_eq!(tiles.len(), 9, "removed tile is back");
    assert_eq!(tiles[0].control, first_tile_control, "tile returned to its original slot");
    assert!(s.state.settings.keys("command.Brush").contains(&new_key), "Preferences key edit stays intact");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 2 } }).unwrap();
    let reload_notice = s.state.notice.clone().expect("second tile undo notice");
    let mut from_other_window = s.state.settings.clone();
    from_other_window.ensure_quick_menus_materialized()[0].tabs.push(QuickMenuTab {
        content: QuickMenuTabContent::Panel { panel: Panel::Layers },
        size: None,
    });
    s.apply_settings(from_other_window).unwrap();
    assert!(s.state.settings.effective_quick_menus()[0].tab_for_panel(Panel::Layers).is_some());

    s.dispatch(UiAction::Notice { id: reload_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 9, "removed tile returns");
    assert!(s.state.settings.effective_quick_menus()[0].tab_for_panel(Panel::Layers).is_some(), "tab added by another window stays");

    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveOpener { menu: STARTER_QUICK_MENU_ID, opener: y.clone() } }).unwrap();
    let opener_notice = s.state.notice.clone().expect("opener undo notice");
    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, "command.Brush", "y", false);
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    s.dispatch(UiAction::CloseSettings).unwrap();
    s.dispatch(UiAction::Notice { id: opener_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.state.settings.keys("command.Brush").contains(&KeyChord::new("y", Modifiers::default())));
    assert!(!s.state.settings.quick_menu_keys(STARTER_QUICK_MENU_ID, Platform::Gtk).contains(&KeyChord::new("y", Modifiers::default())),
        "opener now owned by Brush is left out on Undo");
}

#[test]
fn quick_menu_move_tile_to_same_slot_is_a_noop_and_preserves_undo() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let saves = |s: &UiSession<Recorder>| s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count();
    let tile_ids = |s: &UiSession<Recorder>| -> Vec<u32> {
        s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().iter().map(|t| t.id).collect()
    };

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 9 } }).unwrap();
    let undo_notice = s.state.notice.clone().expect("undo notice");
    let before_ids = tile_ids(&s);
    let saves_before = saves(&s);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::MoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 2, before: Some(2) } }).unwrap();
    assert_eq!(tile_ids(&s), before_ids, "dropping a tile onto itself leaves order unchanged");
    assert_eq!(saves(&s), saves_before, "no-op move does not save");
    assert!(s.state.notice.is_some(), "no-op move does not clear Undo");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::MoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 2, before: Some(3) } }).unwrap();
    assert_eq!(tile_ids(&s), before_ids, "dropping before next neighbour leaves order unchanged");
    assert_eq!(saves(&s), saves_before);

    let last = *before_ids.last().unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::MoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: last, before: None } }).unwrap();
    assert_eq!(tile_ids(&s), before_ids, "dropping last tile at end leaves order unchanged");
    assert_eq!(saves(&s), saves_before);

    s.dispatch(UiAction::Notice { id: undo_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(tile_ids(&s).len(), 9, "Undo survived no-op moves");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::MoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 1, before: Some(4) } }).unwrap();
    assert_eq!(&tile_ids(&s)[..4], &[2, 3, 1, 4]);
}

#[test]
fn quick_menu_wins_consistently_on_key_tap_and_pen_button_clash() {
    let mut settings = Settings::default();
    let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
    let mut starter = starter_quick_menu();
    starter.openers = Some(vec![
        QuickMenuOpener::Key { chord: chord.clone() },
        QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() },
        QuickMenuOpener::Gesture { trigger: "pen.button.primary".into() },
    ]);
    settings.quick_menus = Some(vec![starter]);
    settings.shortcuts.insert("command.Brush".into(), vec![chord]);
    settings.gestures.insert("touch.tap.2".into(), "command.Undo".into());
    let mut pen_map = std::collections::BTreeMap::new();
    pen_map.insert(ToolCategory::Drawing, "command.Eyedropper".into());
    settings.pen_buttons.insert("pen.button.primary".into(), pen_map);

    let mut s = session(Platform::Android);
    s.set_viewport([1000.0, 800.0], [1000, 800]).unwrap();
    s.apply_settings(settings).unwrap();

    s.input(UiInput::Key {
        key: "k".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers { command: false, shift: true, alt: true },
        editing: false,
        divider: None,
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "key clash opens quick menu");
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "pen button clash opens quick menu");
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false , position: None }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    let touch = |s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pos: [f32; 2], time_ns: u64| {
        s.input(UiInput::Pointer { id, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position: pos, time_ns }).unwrap()
    };
    touch(&mut s, 1, ContactPhase::Down, [200.0, 300.0], 1_000_000);
    touch(&mut s, 2, ContactPhase::Down, [400.0, 300.0], 5_000_000);
    touch(&mut s, 1, ContactPhase::Up, [200.0, 300.0], 40_000_000);
    touch(&mut s, 2, ContactPhase::Up, [400.0, 300.0], 45_000_000);
    assert!(s.state.customization.quick_menu.is_some(), "two-finger tap clash opens quick menu");
}

#[test]
fn quick_menu_preferences_page_search_window_menu_and_edit_tools() {
    let input_pos = SettingsPage::ALL.iter().position(|p| *p == SettingsPage::Input).unwrap();
    let qm_pos = SettingsPage::ALL.iter().position(|p| *p == SettingsPage::QuickMenus).unwrap();
    let shortcuts_pos = SettingsPage::ALL.iter().position(|p| *p == SettingsPage::Shortcuts).unwrap();
    assert_eq!(qm_pos, input_pos + 1);
    assert_eq!(shortcuts_pos, qm_pos + 1);

    let mut s = session(Platform::Android);
    s.set_viewport([1200.0, 800.0], [1200, 800]).unwrap();
    assert!(s.workspace_menu().sections.iter().flatten().any(|i| i.action == Some(UiAction::Invoke { command: CommandId::QuickMenus })));
    invoke(&mut s, CommandId::QuickMenus);
    let view = s.preferences().unwrap();
    assert_eq!(view.page, SettingsPage::QuickMenus);
    assert_eq!(view.quick_menus.menus.len(), 3);
    assert!(!view.quick_menus.can_restore_starter);
    assert!(view.quick_menus.detail.is_none());
    assert!(view.quick_menus.menus[0].tabs.iter().any(|tab| tab.title == "Palettes"));
    assert!(view.quick_menus.menus[0].openers.iter().any(|o| o == "Y"));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::Search { query: "Palettes".into() } }).unwrap();
    let searched = s.preferences().unwrap();
    let qm_result = searched.search_results.iter()
        .find(|r| r.description == "Quick Menus" && r.title.contains("Palettes"))
        .expect("Preferences search finds quick menu by any tab name");
    s.dispatch(UiAction::Preferences { action: qm_result.action.clone() }).unwrap();
    let detail_view = s.preferences().unwrap();
    assert_eq!(detail_view.page, SettingsPage::QuickMenus);
    assert_eq!(detail_view.quick_menus.detail.as_ref().unwrap().id, STARTER_QUICK_MENU_ID);
    assert_eq!(detail_view.navigation.title.as_deref(), Some("Essentials"));
    assert_eq!(detail_view.navigation.back, Some(PreferenceAction::CloseQuickMenu));

    let detail = detail_view.quick_menus.detail.as_ref().unwrap();
    assert!(detail.tabs[0].is_toolbar && detail.tabs[0].can_edit_tools);
    assert!(!detail.tabs[1].is_toolbar && !detail.tabs[1].can_edit_tools);
    s.set_gallery_shown(true);
    assert!(!s.preferences().unwrap().quick_menus.detail.unwrap().tabs[0].can_edit_tools);
    assert!(s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::EditTools {
            menu: STARTER_QUICK_MENU_ID,
            tab: QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID },
        },
    }).is_err());
    s.set_gallery_shown(false);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::EditTools {
            menu: STARTER_QUICK_MENU_ID,
            tab: QuickMenuTabKey::Toolbar { id: STARTER_TOOLS_TOOLBAR_ID },
        },
    }).unwrap();
    assert!(s.preferences().is_none(), "Edit Tools closes Preferences");
    assert_eq!(
        s.state.customization.quick_menu.as_ref().and_then(|d| d.columns.first()).and_then(|c| c.first()),
        Some(&Panel::QuickMenuToolbar(STARTER_TOOLS_TOOLBAR_ID)),
        "Edit Tools opens the menu on the canvas at that tab"
    );

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::OpenSettings { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    let reopened = s.preferences().unwrap();
    assert_eq!(reopened.page, SettingsPage::QuickMenus);
    assert_eq!(reopened.quick_menus.detail.as_ref().unwrap().id, STARTER_QUICK_MENU_ID);

    s.dispatch(UiAction::Preferences { action: PreferenceAction::CloseQuickMenu }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } } }).unwrap();
    let created = s.preferences().unwrap();
    let new_detail = created.quick_menus.detail.as_ref().expect("New Quick Menu opens detail subpage");
    let new_id = new_detail.id;
    assert_ne!(new_id, STARTER_QUICK_MENU_ID);
    assert!(created.quick_menus.opener_page.is_some() && created.capture.is_some(), "New Quick Menu starts waiting for a key");
    assert!(!new_detail.tabs[0].can_remove, "only tab has no remove button");
    s.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    let after_cancel = s.preferences().unwrap();
    assert!(after_cancel.capture.is_none());
    assert!(after_cancel.quick_menus.opener_page.is_none());
    assert!(after_cancel.quick_menus.detail.as_ref().unwrap().openers.is_empty());

    s.state.settings.gestures.insert("touch.tap.4".into(), String::new());
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None } }).unwrap();
    let taps = &s.preferences().unwrap().quick_menus.opener_page.unwrap().finger_taps;
    assert!(taps.iter().any(|c| c.opener == QuickMenuOpener::Gesture { trigger: "touch.tap.4".into() } && c.detail.is_empty()));
    assert!(taps.iter().any(|c| c.opener == QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() } && c.detail == "Now used for Undo"));
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: new_id,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.4".into() },
        },
    }).unwrap();
    assert!(s.preferences().unwrap().capture.is_none(), "free opener adds immediately");
    assert_eq!(s.state.settings.quick_menu_for_gesture("touch.tap.4", Platform::Android), Some(new_id));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None } }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: new_id,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() },
        },
    }).unwrap();
    let conflict_view = s.preferences().unwrap();
    let conflict = conflict_view.quick_menus.opener_page.as_ref().unwrap().conflict.as_ref().unwrap();
    assert_eq!(conflict.detail, "Now used for Undo");
    let confirm = conflict_view.capture.as_ref().unwrap().confirm_action();
    s.dispatch(UiAction::Preferences { action: confirm }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture("touch.tap.2", Platform::Android), Some(new_id));
    assert!(s.state.settings.gesture_binding("touch.tap.2").is_empty());

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.can_restore_starter);
    let undo_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: undo_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(!s.preferences().unwrap().quick_menus.can_restore_starter);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.can_restore_starter);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
    assert!(!s.preferences().unwrap().quick_menus.can_restore_starter);
}

#[test]
fn quick_menu_shortcut_editor_effective_right_click_keymap_round_trip_and_atomic_transfer() {
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
    let qm_id = quick_menu_action_id(STARTER_QUICK_MENU_ID);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditShortcut { id: qm_id.clone() } }).unwrap();
    let ed = s.preferences().unwrap().shortcut_editor.expect("shortcut editor opens for quick menu");
    assert_eq!(ed.bindings, vec!["Y"]);
    assert_eq!(ed.keys, vec![vec!["Y".to_string()]]);
    assert_eq!(ed.defaults, vec!["Y"]);
    assert!(ed.can_add);
    assert!(!ed.modified);

    let k1 = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
    let k2 = KeyChord::new("j", Modifiers { command: false, shift: true, alt: true });
    let k3 = KeyChord::new("u", Modifiers { command: false, shift: true, alt: true });
    for chord in [k1.clone(), k2.clone(), k3.clone()] {
        s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: qm_id.clone() } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { replace: false, shown: None } }).unwrap();
    }
    let full = s.preferences().unwrap().shortcut_editor.unwrap();
    assert_eq!(full.bindings.len(), crate::shortcuts::MAX_SHORTCUTS);
    assert!(!full.can_add, "shortcut editor counts the menu's own keys");
    assert!(full.modified);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::RemoveShortcut { id: qm_id.clone(), index: 0 } }).unwrap();
    assert_eq!(s.preferences().unwrap().shortcut_editor.unwrap().bindings.len(), crate::shortcuts::MAX_SHORTCUTS - 1);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ResetShortcut { id: qm_id.clone() } }).unwrap();
    let reset = s.preferences().unwrap().shortcut_editor.unwrap();
    assert_eq!(reset.bindings, vec!["Y"]);
    assert!(!reset.modified);
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk), Some(STARTER_QUICK_MENU_ID));

    let brush_id = CommandId::Brush.shortcut_id();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: brush_id } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: KeyChord::new("y", Modifiers::default()) } }).unwrap();
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    s.dispatch(UiAction::Preferences { action: confirm }).unwrap();
    assert!(s.state.settings.quick_menus.as_ref().unwrap()[0].openers.is_some());
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SelectKeymap { id: "clip-studio".into() } }).unwrap();
    assert_eq!(
        s.state.settings.quick_menu_for_right_click(Platform::Gtk),
        None,
        "switching to Clip Studio Paint Style hides incompatible right-click even on explicit opener lists"
    );
    let starter = &s.state.settings.effective_quick_menus()[0];
    assert!(!s.state.settings.quick_menu_openers(starter, Platform::Gtk).contains(&QuickMenuOpener::RightClick));
    assert!(s.preferences().unwrap().shortcuts.iter().find(|r| r.id == qm_id).unwrap().gestures.iter().all(|g| !g.contains("Right")));
    let rc_owner = s.state.settings.opener_owner(STARTER_QUICK_MENU_ID, &QuickMenuOpener::RightClick, Platform::Gtk, None, &english);
    assert!(matches!(rc_owner, Some(QuickMenuOpenerOwner::OtherMenu(_) | QuickMenuOpenerOwner::Action(_))));
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener { menu: STARTER_QUICK_MENU_ID, opener: QuickMenuOpener::RightClick, replace: true },
    }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));

    let mut capy = Settings::default();
    let mut holds = capy.hold_keys(Platform::Gtk);
    holds.push(HoldKey {
        key: KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers { command: false, shift: false, alt: true }),
        actions: std::collections::BTreeMap::from([(ToolCategory::Drawing, "command.Eyedropper".into())]),
    });
    capy.hold_keys = Some(holds);
    let exported = crate::keymaps::export(&capy);
    let base = Settings::default();
    let imported = crate::keymaps::import_typed(&base, &exported, Platform::Gtk, &english).unwrap();
    assert!(
        !imported.preview.body.contains("Right"),
        "compatible plain right-drag on Pan and Alt+right do not steal right-click: {}",
        imported.preview.body
    );
    let mut applied = base.clone();
    imported.apply(&mut applied, Platform::Gtk);
    assert_eq!(applied.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));

    let mut steal_rc = Settings::default();
    let mut steal_holds = steal_rc.hold_keys(Platform::Gtk);
    for h in &mut steal_holds {
        if h.key == KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers::default()) {
            h.actions = std::collections::BTreeMap::from([(ToolCategory::Drawing, "command.Eyedropper".into())]);
        }
    }
    steal_rc.hold_keys = Some(steal_holds);
    let exported_steal = crate::keymaps::export(&steal_rc);
    let imported_steal = crate::keymaps::import_typed(&base, &exported_steal, Platform::Gtk, &english).unwrap();
    assert!(
        imported_steal.preview.body.contains("Right") && imported_steal.preview.body.contains("Essentials"),
        "real right-click loss appears in import preview: {}",
        imported_steal.preview.body
    );
    let mut applied_steal = base.clone();
    imported_steal.apply(&mut applied_steal, Platform::Gtk);
    assert_eq!(applied_steal.quick_menu_for_right_click(Platform::Gtk), None);

    let mut atomic = Settings::default();
    let undo_key = atomic.keys(&CommandId::Undo.shortcut_id())[0].clone();
    assert!(atomic.transfer_key_binding(&quick_menu_action_id(999), undo_key.clone(), None, true, Platform::Gtk, &english).is_err());
    assert!(
        atomic.keys(&CommandId::Undo.shortcut_id()).contains(&undo_key),
        "failed destination transfer must not remove the old binding"
    );
}

#[test]
fn quick_menu_saved_fields_decode_leniently() {
    let malformed_opt = r#"{
        "quick_menus": [
            {
                "id": 7,
                "tabs": [
                    {
                        "kind": "toolbar",
                        "id": 9,
                        "name": "Kept",
                        "icon": 123,
                        "tile_style": "medium",
                        "size": [320],
                        "tiles": [{"id": 1, "control": {"kind": "command", "command": "brush"}}]
                    }
                ],
                "openers": []
            }
        ]
    }"#;
    let restored = Settings::restore(malformed_opt);
    let menus = restored.effective_quick_menus();
    assert!(matches!(menus, std::borrow::Cow::Borrowed(_)), "explicit menus borrow without cloning");
    assert_eq!(menus.len(), 1);
    assert_eq!(menus[0].id, 7);
    assert_eq!(menus[0].tabs[0].size, None);
    let QuickMenuTabContent::Toolbar { icon, tiles, .. } = &menus[0].tabs[0].content else { panic!("expected toolbar") };
    assert_eq!(*icon, None);
    assert_eq!(tiles.len(), 1);
}

#[test]
fn quick_menu_ids_drop_high_values_and_allocate_below_group_bit() {
    let high_ids = r#"{
        "quick_menus": [
            {
                "id": 2,
                "tabs": [
                    {
                        "kind": "toolbar",
                        "id": 1,
                        "name": "One",
                        "tile_style": "medium",
                        "tiles": [
                            {"id": 1, "control": {"kind": "command", "command": "brush"}},
                            {"id": 4294967295, "control": {"kind": "command", "command": "fill"}}
                        ]
                    },
                    {
                        "kind": "toolbar",
                        "id": 2147483647,
                        "name": "MaxValid",
                        "tile_style": "medium",
                        "tiles": []
                    }
                ],
                "openers": []
            },
            {
                "id": 2147483648,
                "tabs": [{"kind": "panel", "panel": "layers"}]
            },
            {
                "id": 8,
                "tabs": [
                    {
                        "kind": "toolbar",
                        "id": 4294967295,
                        "name": "HighTb",
                        "tile_style": "medium",
                        "tiles": []
                    }
                ]
            }
        ]
    }"#;
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.state.settings = Settings::restore(high_ids);
    let restored = s.state.settings.effective_quick_menus();
    assert_eq!(restored.len(), 1, "menu/toolbar IDs at or above the group bit are dropped");
    let QuickMenuTabContent::Toolbar { tiles, .. } = &restored[0].tabs[0].content else { panic!("expected toolbar") };
    assert_eq!(tiles.len(), 1, "tile IDs at or above the group bit are dropped");
    assert_eq!(tiles[0].id, 1);
    drop(restored);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
    let after_restore = s.state.settings.effective_quick_menus();
    assert_eq!(after_restore[0].id, STARTER_QUICK_MENU_ID);
    for tab in &after_restore[0].tabs {
        if let QuickMenuTabContent::Toolbar { id, .. } = tab.content {
            assert!(id > 0 && id < QUICK_MENU_TAB_GROUP_BASE && id != 1 && id != QUICK_MENU_TAB_GROUP_BASE - 1);
        }
    }
    drop(after_restore);

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::InsertControl {
            menu: 2,
            toolbar: 1,
            before: None,
            control: ToolbarControl::Command { command: CommandId::Eraser },
        },
    }).unwrap();
    let menus = s.state.settings.effective_quick_menus();
    let QuickMenuTabContent::Toolbar { tiles, .. } = &menus.last().unwrap().tabs[0].content else {
        panic!("expected toolbar");
    };
    assert_eq!(tiles.len(), 2);
    assert_eq!(tiles[1].id, 2);
}

#[test]
fn quick_menu_opening_place_uses_canvas_center_after_chrome_contact() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.input(UiInput::Pointer {
        id: 1,
        phase: ContactPhase::Move,
        kind: PointerKind::Mouse,
        button: PointerButton::Primary,
        position: [900.0, 620.0],
        time_ns: 1,
    }).unwrap();
    s.input(UiInput::Chrome {
        event: ChromeEvent::Contact,
        facts: ChromeFacts::default(),
        viewport: [1280.0, 800.0],
    }).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    let free = s.state.workspace.layout.free_area([1280.0, 800.0]);
    let center = [free.x + free.width * 0.5, free.y + free.height * 0.5];
    let origin = s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().origin;
    assert!(
        (origin[0] - center[0]).abs() < 1.0 && (origin[1] - center[1]).abs() < 1.0,
        "after chrome contact, menu opens at canvas center {center:?}, got {origin:?}"
    );
}

#[test]
fn quick_menu_arrow_keys_do_not_nudge_layer() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    let before_doc = s.engine.document().clone();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some());
    let nudge_reply = s.input(UiInput::Key { key: "ArrowRight".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(!nudge_reply.handled, "Move tool must not nudge layer while quick menu is open");
    assert_eq!(s.engine.document(), &before_doc);
}

#[test]
fn quick_menu_dividers_collapse_and_undo_restores_them() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.state.settings.quick_menus = Some(vec![QuickMenu {
        id: 1,
        tabs: vec![QuickMenuTab {
            content: QuickMenuTabContent::Toolbar {
                id: 1,
                name: "Divs".into(),
                icon: None,
                tile_style: TileStyle::Medium,
                tiles: vec![
                    ToolbarTile::new(1, ToolbarControl::Command { command: CommandId::Brush }),
                    ToolbarTile::new(2, ToolbarControl::Divider),
                    ToolbarTile::new(3, ToolbarControl::Command { command: CommandId::Eraser }),
                    ToolbarTile::new(4, ToolbarControl::Divider),
                    ToolbarTile::new(5, ToolbarControl::Command { command: CommandId::Fill }),
                ],
            },
            size: None,
        }],
        openers: Some(Vec::new()),
        while_held: Vec::new(),
    }]);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: 1, toolbar: 1, tile: 3 } }).unwrap();
    let QuickMenuTabContent::Toolbar { tiles: after_remove, .. } = &s.state.settings.effective_quick_menus()[0].tabs[0].content else {
        panic!("expected toolbar");
    };
    let controls_after: Vec<_> = after_remove.iter().map(|t| t.control).collect();
    assert_eq!(
        controls_after,
        vec![
            ToolbarControl::Command { command: CommandId::Brush },
            ToolbarControl::Divider,
            ToolbarControl::Command { command: CommandId::Fill },
        ],
        "removing tile between dividers collapses adjacent dividers via splice_toolbar"
    );
    let undo_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: undo_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    let QuickMenuTabContent::Toolbar { tiles: after_undo, .. } = &s.state.settings.effective_quick_menus()[0].tabs[0].content else {
        panic!("expected toolbar");
    };
    let controls_undo: Vec<_> = after_undo.iter().map(|t| t.control).collect();
    assert_eq!(
        controls_undo,
        vec![
            ToolbarControl::Command { command: CommandId::Brush },
            ToolbarControl::Divider,
            ToolbarControl::Command { command: CommandId::Eraser },
            ToolbarControl::Divider,
            ToolbarControl::Command { command: CommandId::Fill },
        ],
        "Undo restores both removed tile and its collapsed divider"
    );
}

#[test]
fn quick_menu_resize_unmoved_saves_nothing_and_single_axis_keeps_other_saved_axis() {
    let mut s = session(Platform::Gtk);
    let big_vp = [1280.0, 1000.0];
    let small_vp = [680.0, 440.0];
    s.set_viewport(big_vp, [1280, 1000]).unwrap();
    let color_key = QuickMenuTabKey::Panel { panel: Panel::Color };

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(color_key), origin: Some([300.0, 300.0]) },
    }).unwrap();
    let saves_before = s.state.requests.len();
    let edge_pt = [520.0, 300.0];
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Down, position: edge_pt, viewport: big_vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Up, position: edge_pt, viewport: big_vp },
    }).unwrap();
    assert_eq!(s.state.requests.len(), saves_before, "unmoved edge click on natural tab saves nothing");
    let color_size = s.state.settings.effective_quick_menus()[0]
        .tabs.iter().find(|t| t.key() == color_key).unwrap().size;
    assert_eq!(color_size, None, "unmoved edge click keeps natural size as None");

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize { menu: STARTER_QUICK_MENU_ID, tab: color_key, size: Some([420.0, 760.0]) },
    }).unwrap();
    s.set_viewport(small_vp, [680, 440]).unwrap();
    let saves_before = s.state.requests.len();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Down, position: [420.0, 220.0], viewport: small_vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Up, position: [420.0, 220.0], viewport: small_vp },
    }).unwrap();
    assert_eq!(s.state.requests.len(), saves_before, "unmoved click while clamped saves nothing");
    let color_size = s.state.settings.effective_quick_menus()[0]
        .tabs.iter().find(|t| t.key() == color_key).unwrap().size;
    assert_eq!(color_size, Some([420.0, 760.0]), "clamped saved size survives unmoved click");

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Down, position: [420.0, 220.0], viewport: small_vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Move, position: [460.0, 220.0], viewport: small_vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Up, position: [460.0, 220.0], viewport: small_vp },
    }).unwrap();
    let saved_after = s.state.settings.effective_quick_menus()[0]
        .tabs.iter().find(|t| t.key() == color_key).unwrap().size.unwrap();
    assert!((saved_after[0] - 460.0).abs() < 1.0, "resized width updates to ~460, got {}", saved_after[0]);
    assert_eq!(saved_after[1], 760.0, "resizing X preserves saved Y even while Y was clamped by small viewport");
}

#[test]
fn quick_menu_toolbar_cannot_resize_below_reflow_height() {
    let mut s = session(Platform::Gtk);
    let vp = [1280.0, 900.0];
    s.set_viewport(vp, [1280, 900]).unwrap();
    let qm_tab = QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID };
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(qm_tab), origin: Some([500.0, 400.0]) },
    }).unwrap();
    let drawer = s.state.customization.quick_menu.clone().unwrap();
    let natural_w = s.state.customization.drawer_measure(&drawer, &s.layout_resolve_input(), vp).unwrap().placement.bounds.width;
    let natural_body_h = s.state.workspace.layout.quick_menu_toolbar_height(qm_tab.panel(), natural_w);
    let natural_total_h = TAB_BAR_HEIGHT + natural_body_h;

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Down, position: [500.0, 500.0], viewport: vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Move, position: [500.0, 200.0], viewport: vp },
    }).unwrap();
    let moved_h = s.state.customization.quick_menu.as_ref().unwrap()
        .quick_menu.as_ref().unwrap().tab_size.map_or(natural_total_h, |sz| sz[1]);
    assert!(moved_h >= natural_total_h - 0.5, "pulling bottom edge up cannot shrink toolbar below 3-row reflow height {natural_total_h}, got {moved_h}");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Up, position: [500.0, 200.0], viewport: vp },
    }).unwrap();
    assert_eq!(
        s.state.settings.effective_quick_menus()[0].tabs[0].size,
        None,
        "clamped no-op shrink leaves natural size untouched"
    );

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize { menu: STARTER_QUICK_MENU_ID, tab: qm_tab, size: Some([natural_w, 80.0]) },
    }).unwrap();
    let drawer = s.state.customization.quick_menu.clone().unwrap();
    let placed = s.state.customization.drawer_measure(&drawer, &s.layout_resolve_input(), vp).unwrap()
        .placement(&[natural_total_h]).unwrap();
    assert!(
        placed.bounds.height >= natural_total_h - 0.5,
        "layout never clips a saved toolbar height below reflow height {natural_total_h}, got {}",
        placed.bounds.height
    );

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize { menu: STARTER_QUICK_MENU_ID, tab: qm_tab, size: Some([natural_w + 180.0, natural_total_h]) },
    }).unwrap();
    let wide_w = natural_w + 180.0;
    let wide_reflow_h = TAB_BAR_HEIGHT + s.state.workspace.layout.quick_menu_toolbar_height(qm_tab.panel(), wide_w);
    assert!(wide_reflow_h < natural_total_h - 10.0, "wider toolbar needs fewer rows");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Down, position: [500.0, 500.0], viewport: vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Move, position: [500.0, 300.0], viewport: vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase: ContactPhase::Up, position: [500.0, 300.0], viewport: vp },
    }).unwrap();
    let shrunk = s.state.settings.effective_quick_menus()[0].tabs[0].size.unwrap();
    assert!(
        (shrunk[1] - wide_reflow_h).abs() < 1.0,
        "wider toolbar can shrink down to its new reflow height {wide_reflow_h}, got {}",
        shrunk[1]
    );

    let narrow_w = 180.0;
    let narrow_reflow_h = TAB_BAR_HEIGHT + s.state.workspace.layout.quick_menu_toolbar_height(qm_tab.panel(), narrow_w);
    assert!(narrow_reflow_h > shrunk[1] + 10.0);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Down, position: [500.0, 400.0], viewport: vp },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Move, position: [500.0 - (wide_w - narrow_w), 400.0], viewport: vp },
    }).unwrap();
    let narrowed_h = s.state.customization.quick_menu.as_ref().unwrap()
        .quick_menu.as_ref().unwrap().tab_size.unwrap()[1];
    assert!(
        narrowed_h >= narrow_reflow_h - 1.0,
        "narrowing toolbar expands live height to fit reflowed rows {narrow_reflow_h}, got {narrowed_h}"
    );
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Resize { edge: ResizeEdge::Right, phase: ContactPhase::Cancel, position: [500.0, 400.0], viewport: vp },
    }).unwrap();
}

#[test]
fn removing_the_open_tab_shows_the_remembered_one_and_the_same_key_still_closes_the_menu() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let quick_menu = |s: &mut UiSession<Recorder>, action| s.dispatch(UiAction::QuickMenu { action }).unwrap();
    let toggle = || QuickMenuAction::Toggle { menu: STARTER_QUICK_MENU_ID, origin: None };
    let select = |panel| QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel, top_left: None };
    quick_menu(&mut s, toggle());
    quick_menu(&mut s, select(Panel::Brushes));
    quick_menu(&mut s, toggle());
    quick_menu(&mut s, toggle());
    quick_menu(&mut s, select(Panel::Color));
    quick_menu(&mut s, QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color });
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns, vec![vec![Panel::Brushes]]);
    quick_menu(&mut s, toggle());
    assert!(s.state.customization.quick_menu.is_none());
}

#[test]
fn quick_menu_cancelled_drag_restores_tab_and_unchanged_close_does_not_overwrite_settings() {
    let mut s = session(Platform::Gtk);
    let vp = [1280.0, 800.0];
    s.set_viewport(vp, [1280, 800]).unwrap();
    let tools_key = QuickMenuTabKey::Toolbar { id: STARTER_TOOLS_TOOLBAR_ID };
    let qm_key = QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID };
    let color_key = QuickMenuTabKey::Panel { panel: Panel::Color };

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(tools_key), origin: Some([500.0, 400.0]) },
    }).unwrap();
    let tools_tile = s.state.workspace.layout.panel(tools_key.panel()).unwrap().tiles()[0].id;
    s.dispatch(UiAction::DragWorkspace {
        item: DockItem::Tile { panel: tools_key.panel(), tile: tools_tile },
        phase: ContactPhase::Down,
        position: [500.0, 420.0],
        viewport: vp,
        tabs: Default::default(),
        drop_under: DropSurface::QuickMenu,
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: qm_key.panel(), top_left: None },
    }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], qm_key.panel());

    s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert_eq!(
        s.state.customization.quick_menu.as_ref().unwrap().columns[0][0],
        tools_key.panel(),
        "cancelling drag immediately restores the pre-drag tab"
    );
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) },
    }).unwrap();
    assert_eq!(
        s.state.customization.quick_menu.as_ref().unwrap().columns[0][0],
        tools_key.panel(),
        "reopening after cancelled drag returns to Tools, not previewed Quick Menu"
    );

    let dock_tile = s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
        .iter().find(|t| t.control == ToolbarControl::Command { command: CommandId::Brush }).unwrap().id;
    let dock_bounds = s.layout(vp).groups.into_iter().find(|g| g.active == Panel::Toolbar).unwrap().bounds;
    let dock_start = [dock_bounds.x + 16.0, dock_bounds.y + 16.0];
    s.dispatch(UiAction::DragWorkspace {
        item: DockItem::Tile { panel: Panel::Toolbar, tile: dock_tile },
        phase: ContactPhase::Down,
        position: dock_start,
        viewport: vp,
        tabs: Default::default(),
        drop_under: DropSurface::Chrome,
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: qm_key.panel(), top_left: None },
    }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], qm_key.panel());
    let release_regions = s.drag_workspace(
        DockItem::Tile { panel: Panel::Toolbar, tile: dock_tile },
        ContactPhase::Up,
        [1100.0, 720.0],
        vp,
        Default::default(),
        DropSurface::Canvas,
    ).unwrap();
    assert_eq!(
        s.state.customization.quick_menu.as_ref().unwrap().columns[0][0],
        tools_key.panel(),
        "dropping a docked tool over canvas after spring-opening another tab puts the menu back on Tools"
    );
    assert_ne!(
        release_regions & regions::CUSTOMIZATION,
        0,
        "drag_workspace reports CUSTOMIZATION when restoring the pre-drag tab"
    );

    let mut other_window = s.state.settings.clone();
    other_window.quick_menu_tabs.insert(STARTER_QUICK_MENU_ID, color_key);
    s.apply_settings(other_window).unwrap();
    let saves_before = s.state.requests.len();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    assert_eq!(s.state.requests.len(), saves_before, "closing without changing tab writes nothing");
    assert_eq!(
        s.state.settings.quick_menu_tabs.get(&STARTER_QUICK_MENU_ID).copied(),
        Some(color_key),
        "closing unchanged tab preserves another window's saved last tab"
    );
}

#[test]
fn quick_menu_preferences_icons_remove_label_close_path_and_subpage_reconcile() {
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddTab {
            menu: STARTER_QUICK_MENU_ID,
            tab: QuickMenuNewTab::CopyToolbar { source: Panel::Toolbar },
        },
    }).unwrap();
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID },
    }).unwrap();
    let prefs = s.preferences().unwrap();
    assert_eq!(prefs.quick_menus.copy.remove_opener, "Remove");
    let detail = prefs.quick_menus.detail.as_ref().unwrap();
    let copied = detail.tabs.last().unwrap();
    let expected_icon = s.state.workspace.layout.panel_label_icon(copied.panel, &english).1;
    assert_eq!(copied.icon, expected_icon, "Preferences Tabs row matches menu tab strip icon");
    assert_ne!(copied.icon, copied.panel.icon(), "copied toolbar uses its own tool icon rather than generic toolbar icon");

    s.state.preferences.query = "stale query".into();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::EditTools {
            menu: STARTER_QUICK_MENU_ID,
            tab: copied.key,
        },
    }).unwrap();
    assert!(!s.state.settings_open);
    assert!(s.state.preferences.query.is_empty(), "Edit Tools closes Preferences via CloseSettings and resets state");
    assert_eq!(s.state.preferences.quick_menu_editor, None);
    assert!(s.state.customization.quick_menu.is_some());
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu {
            tab: QuickMenuNewTab::Panel { panel: Panel::Layers },
        },
    }).unwrap();
    let second_id = s.state.settings.effective_quick_menus().last().unwrap().id;
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::EditQuickMenu { menu: second_id },
    }).unwrap();
    assert!(s.preferences().unwrap().navigation.subpage);
    let mut without_second = s.state.settings.clone();
    without_second.quick_menus = Some(vec![starter_quick_menu()]);
    s.apply_settings(without_second).unwrap();
    assert_eq!(s.state.preferences.quick_menu_editor, None, "reload removing edited menu clears editor");
    assert!(!s.preferences().unwrap().navigation.subpage, "navigation.subpage clears after reload removes edited menu");
}

#[test]
fn quick_menu_editing_key_in_clip_studio_keeps_hidden_right_click() {
    let y = KeyChord::new("y", Modifiers::default());
    let u = KeyChord::new("F9", Modifiers::default());

    for remove_y_first in [false, true] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
        if remove_y_first {
            s.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::RemoveOpener {
                    menu: STARTER_QUICK_MENU_ID,
                    opener: QuickMenuOpener::Key { chord: y.clone() },
                },
            }).unwrap();
        }
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::SelectKeymap { id: "clip-studio".into() },
        }).unwrap();
        assert_eq!(s.state.preferences.error, None);
        assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), None);
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddOpener {
                menu: STARTER_QUICK_MENU_ID,
                opener: QuickMenuOpener::Key { chord: u.clone() },
                replace: false,
            },
        }).unwrap();
        assert_eq!(
            s.state.settings.quick_menu_for_right_click(Platform::Gtk),
            None,
            "remove_y_first={remove_y_first}: right-click stays hidden while Clip Studio Paint Style is active"
        );
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::SelectKeymap { id: "capy".into() },
        }).unwrap();
        assert_eq!(s.state.preferences.error, None);
        assert_eq!(
            s.state.settings.quick_menu_for_right_click(Platform::Gtk),
            Some(STARTER_QUICK_MENU_ID),
            "remove_y_first={remove_y_first}: right-click returns after switching back to Capy style"
        );
        assert_eq!(
            s.state.settings.quick_menu_for_key(&u, Platform::Gtk),
            Some(STARTER_QUICK_MENU_ID),
            "remove_y_first={remove_y_first}: added key survives switching back"
        );
    }
}

#[test]
fn quick_menu_reset_binding_and_reset_all_keep_single_owner() {
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    let undo_id = CommandId::Undo.shortcut_id();
    let undo_key = s.state.settings.keys(&undo_id)[0].clone();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::Key { chord: undo_key.clone() },
            replace: true,
        },
    }).unwrap();
    assert!(!s.state.settings.keys(&undo_id).contains(&undo_key));
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SearchShortcuts { query: "Undo".into() } }).unwrap();
    assert!(s.preferences().unwrap().shortcut_editor.is_none());
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ResetShortcut { id: undo_id.clone() } }).unwrap();
    assert!(
        !s.state.settings.keys(&undo_id).contains(&undo_key),
        "Reset must not give Undo a key still owned by a quick menu"
    );
    let expected_err = {
        let mut args = crate::localization::FluentArgs::new();
        args.set("action", "Essentials");
        english.format(MessageId::SETTINGS_REMOVE_SHORTCUT_FIRST, &args)
    };
    let view = s.preferences().unwrap();
    assert_eq!(view.shortcut_editor.as_ref().map(|e| e.id.as_str()), Some(undo_id.as_str()));
    assert_eq!(view.error.as_deref(), Some(expected_err.as_str()));

    let mut other_action = session(Platform::Gtk);
    let redo_id = CommandId::Redo.shortcut_id();
    other_action.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
    other_action.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: redo_id.clone() } }).unwrap();
    other_action.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: undo_key.clone() } }).unwrap();
    let confirm = other_action.preferences().unwrap().capture.unwrap().confirm_action();
    other_action.dispatch(UiAction::Preferences { action: confirm }).unwrap();
    other_action.dispatch(UiAction::Preferences { action: PreferenceAction::CloseShortcutEditor }).unwrap();
    other_action.dispatch(UiAction::Preferences { action: PreferenceAction::SearchShortcuts { query: "Undo".into() } }).unwrap();
    assert!(other_action.preferences().unwrap().shortcut_editor.is_none());
    other_action.dispatch(UiAction::Preferences { action: PreferenceAction::ResetShortcut { id: undo_id.clone() } }).unwrap();
    let other_view = other_action.preferences().unwrap();
    assert_eq!(other_view.shortcut_editor.as_ref().map(|e| e.id.as_str()), Some(undo_id.as_str()));
    assert!(
        other_view.error.as_deref().is_some_and(|e| e.contains("Redo")),
        "refused reset from list opens Undo editor showing conflicting action: {:?}",
        other_view.error
    );

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let custom_id = s.state.settings.effective_quick_menus().last().unwrap().id;
    let f9 = KeyChord::new("F9", Modifiers::default());
    let y = KeyChord::new("y", Modifiers::default());
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Key { chord: f9.clone() },
            replace: false,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Key { chord: y.clone() },
            replace: true,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::RightClick,
            replace: true,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() },
            replace: true,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.tertiary".into() },
            replace: true,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.4".into() },
            replace: true,
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::Key { chord: undo_key.clone() },
            replace: true,
        },
    }).unwrap();

    s.dispatch(UiAction::Preferences { action: PreferenceAction::ResetAllShortcuts }).unwrap();
    let menus = s.state.settings.effective_quick_menus();
    let starter = menus.iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap();
    let custom = menus.iter().find(|m| m.id == custom_id).unwrap();
    assert_eq!(starter.openers, None, "ResetAllShortcuts returns starter to default openers");
    assert!(s.state.settings.keys(&undo_id).contains(&undo_key), "Undo regains Ctrl+Z");
    assert_eq!(s.state.settings.quick_menu_for_key(&undo_key, Platform::Gtk), None);
    assert_eq!(s.state.settings.quick_menu_for_key(&y, Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    let custom_openers = s.state.settings.quick_menu_openers(custom, Platform::Gtk);
    assert!(custom_openers.contains(&QuickMenuOpener::Key { chord: f9 }), "unclaimed custom key survives Reset All");
    assert!(
        custom_openers.contains(&QuickMenuOpener::Gesture { trigger: "pen.button.tertiary".into() }),
        "unclaimed third pen button survives Reset All"
    );
    assert!(!custom_openers.contains(&QuickMenuOpener::Gesture { trigger: "touch.tap.4".into() }), "4-finger tap returns to Zen Mode default");
    assert!(!custom_openers.contains(&QuickMenuOpener::Key { chord: undo_key }));
    assert!(!custom_openers.contains(&QuickMenuOpener::Key { chord: y }));
    assert!(!custom_openers.contains(&QuickMenuOpener::RightClick));
    assert!(!custom_openers.contains(&QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() }));
}

#[test]
fn quick_menu_per_tool_owner_summary_and_keymap_import_preview() {
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    let mut pen_map = std::collections::BTreeMap::new();
    pen_map.insert(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id());
    pen_map.insert(ToolCategory::Selection, CommandId::Hand.shortcut_id());
    s.state.settings.pen_buttons.insert("pen.button.primary".into(), pen_map.clone());

    let mut holds = s.state.settings.hold_keys(Platform::Gtk);
    let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
    let right_hold = holds.iter_mut().find(|h| h.key == right_key).unwrap();
    right_hold.actions.insert(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id());
    right_hold.actions.insert(ToolCategory::Selection, CommandId::Hand.shortcut_id());
    crate::shortcut_page::store_modifiers(&mut s.state.settings, Platform::Gtk, holds);

    s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.primary".into() },
        },
    }).unwrap();
    let pen_detail = s.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail;
    assert!(
        pen_detail.contains("Sample color") && pen_detail.contains("Pan"),
        "pen button confirmation must name every per-tool action, got: {pen_detail}"
    );

    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::RightClick,
        },
    }).unwrap();
    let rc_detail = s.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail;
    assert!(
        rc_detail.contains("Sample color") && rc_detail.contains("Pan"),
        "right-click confirmation must name every per-tool action, got: {rc_detail}"
    );

    let base = Settings::default();
    let mut file_settings = base.clone();
    let mut upper_map = std::collections::BTreeMap::new();
    upper_map.insert(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id());
    file_settings.pen_buttons.insert("pen.button.secondary".into(), upper_map);
    let exported = crate::keymaps::export(&file_settings);
    let imported = crate::keymaps::import_typed(&base, &exported, Platform::Gtk, &english).unwrap();
    assert!(
        imported.preview.body.contains("Essentials") && imported.preview.body.contains("Sample color"),
        "import preview must show Sample color instead of Nothing for pen button takeover, got: {}",
        imported.preview.body
    );
    assert!(
        !imported.preview.body.contains("Essentials → Nothing"),
        "import preview must not report Nothing when pen button samples color: {}",
        imported.preview.body
    );
}

#[test]
fn quick_menu_adding_right_click_when_unbound_restores_plain_pan_and_keeps_modified_drags() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
    let alt_right = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers { alt: true, ..Default::default() });
    let mut holds = s.state.settings.hold_keys(Platform::Gtk);
    if let Some(h) = holds.iter_mut().find(|h| h.key == right_key) {
        h.actions.clear();
    }
    let alt_hold = crate::shortcuts::HoldKey {
        key: alt_right.clone(),
        actions: [(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id())].into_iter().collect(),
    };
    holds.push(alt_hold.clone());
    crate::shortcut_page::store_modifiers(&mut s.state.settings, Platform::Gtk, holds);
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), None);

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::RightClick,
            replace: false,
        },
    }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    let holds_after = s.state.settings.hold_keys(Platform::Gtk);
    assert_eq!(
        holds_after.iter().find(|h| h.key == alt_right).cloned(),
        Some(alt_hold),
        "modified right-drag stays untouched"
    );

    s.input(UiInput::Pointer {
        id: 1,
        phase: ContactPhase::Down,
        kind: PointerKind::Mouse,
        button: PointerButton::Secondary,
        position: [640.0, 400.0],
        time_ns: 1,
    }).unwrap();
    s.input(UiInput::Pointer {
        id: 1,
        phase: ContactPhase::Up,
        kind: PointerKind::Mouse,
        button: PointerButton::Secondary,
        position: [640.0, 400.0],
        time_ns: 2,
    }).unwrap();
    assert!(
        s.state.customization.quick_menu.is_some(),
        "plain right-click opens the quick menu after adding Right-click from unbound state"
    );
}

#[test]
fn quick_menu_right_click_hidden_never_removed_and_keeps_hold_keys_unpinned() {
    let english = Localizer::shared(UiLanguage::English);
    let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
    let y = KeyChord::new("y", Modifiers::default());

    let click_right = |s: &mut UiSession<Recorder>, t: u64| {
        s.input(UiInput::Pointer {
            id: 1,
            phase: ContactPhase::Down,
            kind: PointerKind::Mouse,
            button: PointerButton::Secondary,
            position: [640.0, 400.0],
            time_ns: t,
        }).unwrap();
        s.input(UiInput::Pointer {
            id: 1,
            phase: ContactPhase::Up,
            kind: PointerKind::Mouse,
            button: PointerButton::Secondary,
            position: [640.0, 400.0],
            time_ns: t + 1,
        }).unwrap();
    };

    for saved_list in [false, true] {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
        if saved_list {
            s.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::RemoveOpener {
                    menu: STARTER_QUICK_MENU_ID,
                    opener: QuickMenuOpener::Key { chord: y.clone() },
                },
            }).unwrap();
        }
        crate::shortcut_page::set_modifier_localized(
            &mut s.state.settings,
            Platform::Gtk,
            &right_key,
            None,
            &CommandId::Eyedropper.shortcut_id(),
            &english,
        ).unwrap();
        assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), None);
        click_right(&mut s, 10);
        assert!(s.state.customization.quick_menu.is_none());

        crate::shortcut_page::set_modifier_localized(
            &mut s.state.settings,
            Platform::Gtk,
            &right_key,
            None,
            &CommandId::Hand.shortcut_id(),
            &english,
        ).unwrap();
        assert_eq!(
            s.state.settings.quick_menu_for_right_click(Platform::Gtk),
            Some(STARTER_QUICK_MENU_ID),
            "saved_list={saved_list}: right-click returns after modifier editor restores Pan"
        );
        click_right(&mut s, 20);
        assert!(s.state.customization.quick_menu.is_some());
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

        let mut import_src = Settings::default();
        crate::shortcut_page::set_modifier_localized(
            &mut import_src,
            Platform::Gtk,
            &right_key,
            None,
            &CommandId::Eyedropper.shortcut_id(),
            &english,
        ).unwrap();
        let exported = crate::keymaps::export(&import_src);
        let imported = crate::keymaps::import_typed(&s.state.settings, &exported, Platform::Gtk, &english).unwrap();
        assert!(
            imported.preview.body.contains("Right") && imported.preview.body.contains("Essentials"),
            "import preview still shows right-click change: {}",
            imported.preview.body
        );
        imported.apply(&mut s.state.settings, Platform::Gtk);
        assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), None);
        crate::shortcut_page::set_modifier_localized(
            &mut s.state.settings,
            Platform::Gtk,
            &right_key,
            None,
            &CommandId::Hand.shortcut_id(),
            &english,
        ).unwrap();
        assert_eq!(
            s.state.settings.quick_menu_for_right_click(Platform::Gtk),
            Some(STARTER_QUICK_MENU_ID),
            "saved_list={saved_list}: right-click returns after keymap import followed by Pan"
        );
        click_right(&mut s, 30);
        assert!(s.state.customization.quick_menu.is_some());
    }

    let mut no_default_right = session(Platform::Gtk);
    no_default_right.state.settings.shortcuts.insert(
        "canvas.pan".into(),
        vec![KeyChord::new(" ", Modifiers::default())],
    );
    assert_eq!(no_default_right.state.settings.hold_keys, None);
    assert!(!no_default_right.state.settings.hold_keys(Platform::Gtk).iter().any(|h| h.key.key == crate::RIGHT_MOUSE_BUTTON));
    no_default_right.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let custom_id = no_default_right.state.settings.effective_quick_menus().last().unwrap().id;
    no_default_right.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id,
            opener: QuickMenuOpener::RightClick,
            replace: true,
        },
    }).unwrap();
    assert_eq!(
        no_default_right.state.settings.hold_keys,
        None,
        "adding RightClick without right-button rows leaves hold_keys unpinned"
    );
    assert_eq!(no_default_right.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(custom_id));

    let mut custom_no_right = session(Platform::Gtk);
    let mut trimmed = custom_no_right.state.settings.default_hold_keys(Platform::Gtk);
    trimmed.retain(|h| h.key.key != crate::RIGHT_MOUSE_BUTTON);
    custom_no_right.state.settings.hold_keys = Some(trimmed.clone());
    custom_no_right.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let custom_id2 = custom_no_right.state.settings.effective_quick_menus().last().unwrap().id;
    custom_no_right.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: custom_id2,
            opener: QuickMenuOpener::RightClick,
            replace: true,
        },
    }).unwrap();
    assert_eq!(
        custom_no_right.state.settings.hold_keys.as_deref(),
        Some(trimmed.as_slice()),
        "adding RightClick with explicit hold_keys lacking right rows leaves hold_keys unchanged"
    );

    let mut hidden_takeover = session(Platform::Gtk);
    crate::shortcut_page::set_modifier_localized(
        &mut hidden_takeover.state.settings,
        Platform::Gtk,
        &right_key,
        None,
        "",
        &english,
    ).unwrap();
    assert_eq!(hidden_takeover.state.settings.quick_menu_for_right_click(Platform::Gtk), None);
    hidden_takeover.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let other_id = hidden_takeover.state.settings.effective_quick_menus().last().unwrap().id;
    hidden_takeover.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: other_id,
            opener: QuickMenuOpener::RightClick,
            replace: false,
        },
    }).unwrap();
    assert_eq!(
        hidden_takeover.state.settings.quick_menu_for_right_click(Platform::Gtk),
        Some(other_id),
        "taking RightClick while starter's RightClick is hidden gives sole ownership to the new menu"
    );
}

#[test]
fn quick_menu_picker_catalog_covers_all_seventeen_content_panels_and_tracks_already_added() {
    let s = session(Platform::Gtk);
    let l = &s.state.localization;
    let groups = s.state.settings.quick_menu_picker_groups(&s.state.workspace.layout, Some(STARTER_QUICK_MENU_ID), l);
    assert_eq!(
        groups.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(),
        ["Toolbars", "Painting", "Layers and filters", "View"]
    );
    assert_eq!(groups[0].items[0].tab, QuickMenuNewTab::NewToolbar);
    assert_eq!(groups[0].items[1].tab, QuickMenuNewTab::StarterToolbar);
    assert_eq!(groups[0].items[1].title, "Essentials");
    assert!(groups[0].items.iter().all(|item| !item.already_added));

    let mut seen = std::collections::HashSet::new();
    for group in &groups[1..] {
        for item in &group.items {
            let QuickMenuNewTab::Panel { panel } = item.tab else { panic!("expected panel") };
            assert!(seen.insert(panel), "duplicate panel {panel:?}");
            let expected_added = matches!(panel, Panel::Brushes | Panel::Color | Panel::Palettes);
            assert_eq!(item.already_added, expected_added, "{panel:?}");
        }
    }
    let all_content: std::collections::HashSet<_> = Panel::ALL.into_iter().filter(|p| p.kind() == PanelKind::Content).collect();
    assert_eq!(seen, all_content);
    assert_eq!(seen.len(), 17);
}

#[test]
fn quick_menu_toolbar_preview_keeps_divider_separated_tools_on_separate_rows() {
    let tiles = vec![
        ToolbarTile::new(1, ToolbarControl::Command { command: CommandId::Pencil }),
        ToolbarTile::new(2, ToolbarControl::Command { command: CommandId::Eraser }),
        ToolbarTile::new(3, ToolbarControl::Divider),
        ToolbarTile::new(4, ToolbarControl::Command { command: CommandId::Fill }),
        ToolbarTile::new(5, ToolbarControl::Command { command: CommandId::Eyedropper }),
    ];
    let QuickMenuTabPreview::Toolbar { width, height, tiles: preview } =
        QuickMenuTab::preview_toolbar(&tiles, TileStyle::Medium)
    else {
        panic!("expected toolbar preview");
    };
    assert!(width > 0.0 && height > 0.0);
    assert_eq!(preview.len(), 5);
    assert_eq!(preview[2].kind, QuickMenuPreviewTileKind::Divider);
    assert!((preview[0].bounds.y - preview[1].bounds.y).abs() < 0.5);
    assert!(preview[2].bounds.y > preview[0].bounds.y + preview[0].bounds.height - 0.5);
    assert!(preview[3].bounds.y > preview[2].bounds.y + preview[2].bounds.height - 0.5);
    assert!((preview[3].bounds.y - preview[4].bounds.y).abs() < 0.5);
}

#[test]
fn restore_essentials_resets_modified_menu_keeps_others_takes_only_free_openers_and_undoes() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    assert!(!s.preferences().unwrap().quick_menus.can_restore_starter);

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let other_id = s.state.settings.effective_quick_menus().last().unwrap().id;
    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener { menu: other_id, opener: y.clone(), replace: true },
    }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::CloseQuickMenu }).unwrap();
    assert!(!s.preferences().unwrap().quick_menus.can_restore_starter, "yielding Y to another menu does not mark Essentials modified");

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Palettes },
    }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.can_restore_starter);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
    let restored = s.preferences().unwrap();
    assert!(!restored.quick_menus.can_restore_starter);
    assert_eq!(restored.quick_menus.menus.len(), 4, "other menus stay");
    assert_eq!(restored.quick_menus.menus[0].tabs.len(), 5);
    assert!(restored.quick_menus.menus[0].highlight.is_some(), "restored Essentials highlights");
    assert_eq!(s.state.settings.quick_menu_for_key(&KeyChord::new("y", Modifiers::default()), Platform::Gtk), Some(other_id));
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.state.notice.as_ref().unwrap().text, "Essentials restored");

    let undo_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: undo_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    let after_undo = s.preferences().unwrap();
    assert!(after_undo.quick_menus.can_restore_starter);
    assert_eq!(after_undo.quick_menus.menus[0].tabs.len(), 4);
}

#[test]
fn undo_brings_back_the_tab_its_notice_names_from_any_drawing_of_the_window() {
    let (mut first, mut second) = (session(Platform::Gtk), session(Platform::Gtk));
    let panels = |s: &UiSession<Recorder>| s.state.settings.effective_quick_menus()[0].tabs.iter().map(|tab| tab.panel()).collect::<Vec<_>>();
    let remove = |s: &mut UiSession<Recorder>, panel| {
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel } }).unwrap();
    };
    remove(&mut first, Panel::Palettes);
    second.inherit_window_state(&first).unwrap();
    let kept = panels(&second);
    remove(&mut second, Panel::Brushes);
    first.inherit_window_state(&second).unwrap();
    assert!(!panels(&first).contains(&Panel::Brushes));
    let id = first.state.notice.as_ref().unwrap().id;
    first.dispatch(UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(panels(&first), kept);
    second.inherit_window_state(&first).unwrap();
    assert!(second.state.notice.is_none() && panels(&second) == kept);
}

#[test]
fn quick_menu_picker_navigation_routes_and_back_creates_nothing() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    assert_eq!(s.preferences().unwrap().navigation.quick_menus, [PreferencesRoute::Root]);

    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenQuickMenuPicker { menu: None } }).unwrap();
    let new_picker = s.preferences().unwrap();
    assert_eq!(new_picker.navigation.quick_menus, [PreferencesRoute::Root, PreferencesRoute::QuickMenuPicker]);
    assert_eq!(new_picker.navigation.title.as_deref(), Some("New Quick Menu"));
    assert_eq!(new_picker.navigation.back, Some(PreferenceAction::CloseQuickMenuPicker));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::CloseQuickMenuPicker }).unwrap();
    let back_list = s.preferences().unwrap();
    assert_eq!(back_list.quick_menus.menus.len(), 3);
    assert_eq!(back_list.navigation.quick_menus, [PreferencesRoute::Root]);

    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenQuickMenuPicker { menu: None } }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::StarterToolbar } }).unwrap();
    let after_create = s.preferences().unwrap();
    assert_eq!(after_create.quick_menus.menus.len(), 4);
    assert_eq!(
        after_create.navigation.quick_menus,
        [PreferencesRoute::Root, PreferencesRoute::QuickMenu, PreferencesRoute::QuickMenuOpener]
    );
    assert_eq!(after_create.navigation.title.as_deref(), Some("Add Key or Button"));
    assert_eq!(after_create.navigation.back, Some(PreferenceAction::CancelShortcut));
    let new_id = after_create.quick_menus.detail.as_ref().unwrap().id;

    s.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenQuickMenuPicker { menu: Some(new_id) } }).unwrap();
    let add_tab = s.preferences().unwrap();
    assert_eq!(
        add_tab.navigation.quick_menus,
        [PreferencesRoute::Root, PreferencesRoute::QuickMenu, PreferencesRoute::QuickMenuPicker]
    );
    assert_eq!(add_tab.navigation.title.as_deref(), Some("Add Tab"));

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddTab { menu: new_id, tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let detail = s.preferences().unwrap();
    assert!(detail.quick_menus.picker.is_none());
    assert_eq!(detail.navigation.quick_menus, [PreferencesRoute::Root, PreferencesRoute::QuickMenu]);
    assert!(detail.quick_menus.detail.as_ref().unwrap().tabs[1].highlight.is_some());
}

#[test]
fn quick_menu_key_page_immediate_commit_same_menu_conflict_change_and_mac_taps() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None },
    }).unwrap();

    let key_page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert_eq!(key_page.title, "Add Key or Button");
    assert_eq!(key_page.prompt, "Press the key or button that will open Essentials");
    assert_eq!(key_page.finger_taps.len(), 3);

    s.input(UiInput::Key {
        key: "y".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    let same = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert_eq!(same.message.as_deref(), Some("Y already opens this menu"));
    assert!(same.conflict.is_none());

    s.input(UiInput::Key {
        key: "b".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    let conflict = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert_eq!(conflict.conflict.as_ref().unwrap().detail, "Now used for Paint tools");
    s.dispatch(UiAction::Preferences { action: PreferenceAction::DismissQuickMenuOpenerConflict }).unwrap();
    let resumed = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(resumed.conflict.is_none() && resumed.message.is_none());

    let saves_before = s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count();
    s.input(UiInput::Key {
        key: "f8".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    let saves_after = s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count();
    assert!(saves_after > saves_before, "free key commits and saves immediately");
    let after_add = s.preferences().unwrap();
    assert!(after_add.quick_menus.opener_page.is_none());
    let f8_opener = QuickMenuOpener::Key { chord: KeyChord::new("f8", Modifiers::default()) };
    let openers = &after_add.quick_menus.detail.as_ref().unwrap().openers;
    let f8_row = openers.iter().find(|o| o.opener == f8_opener).unwrap();
    assert!(f8_row.highlight.is_some());

    let y_opener = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(y_opener.clone()) },
    }).unwrap();
    assert_eq!(s.preferences().unwrap().quick_menus.opener_page.unwrap().title, "Change Y");
    s.input(UiInput::Key {
        key: "f9".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    let replaced = s.preferences().unwrap().quick_menus.detail.unwrap().openers;
    assert_eq!(replaced[0].opener, QuickMenuOpener::Key { chord: KeyChord::new("f9", Modifiers::default()) });
    assert!(!replaced.iter().any(|o| o.opener == y_opener));
    assert!(replaced[0].highlight.is_some());

    let mut web = session(Platform::Web);
    invoke(&mut web, CommandId::QuickMenus);
    web.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None },
    }).unwrap();
    web.input(UiInput::Key {
        key: "w".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers { command: true, ..Default::default() },
        editing: false,
        divider: None,
    }).unwrap();
    let web_err = web.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(web_err.message.is_some() && web_err.conflict.is_none());

    let mut mac = session(Platform::Mac);
    invoke(&mut mac, CommandId::QuickMenus);
    mac.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None },
    }).unwrap();
    assert!(mac.preferences().unwrap().quick_menus.opener_page.unwrap().finger_taps.is_empty());
    assert_eq!(
        mac.state.settings.quick_menu_for_key(&KeyChord::new("y", Modifiers::default()), Platform::Mac),
        Some(STARTER_QUICK_MENU_ID)
    );
}

#[test]
fn captured_key_pen_button_and_right_click_stay_suppressed_until_released_even_after_close() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let new_id = s.preferences().unwrap().quick_menus.detail.unwrap().id;

    let reply = s.input(UiInput::Key {
        key: "f8".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    assert!(reply.handled);
    assert_eq!(s.state.settings.quick_menu_for_key(&KeyChord::new("f8", Modifiers::default()), Platform::Gtk), Some(new_id));
    s.dispatch(UiAction::CloseSettings).unwrap();

    let repeat_reply = s.input(UiInput::Key {
        key: "f8".into(),
        latin: None,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    assert!(repeat_reply.handled);
    assert!(!s.quick_menu_is_open(), "held captured key must stay quiet after Preferences closes");

    s.input(UiInput::Key {
        key: "f8".into(),
        latin: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    s.input(UiInput::Key {
        key: "f8".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(new_id), "fresh press after release opens quick menu");
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None },
    }).unwrap();
    let pen_press = s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: true , position: None }).unwrap();
    assert!(pen_press.handled);
    assert_eq!(s.state.settings.quick_menu_for_gesture("pen.button.tertiary", Platform::Gtk), Some(new_id));
    s.dispatch(UiAction::CloseSettings).unwrap();

    let still_held = s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: true , position: None }).unwrap();
    assert!(still_held.handled);
    assert!(!s.quick_menu_is_open(), "captured pen button stays quiet until released");

    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: false , position: None }).unwrap();
    assert!(!s.quick_menu_is_open());
    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: true , position: None }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(new_id), "pen button works after physical release");
    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: false , position: None }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None },
    }).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.is_some());
    s.input(UiInput::Key {
        key: "escape".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    }).unwrap();
    s.dispatch(UiAction::CloseSettings).unwrap();
    s.input(UiInput::CursorLeave).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
    assert!(s.interaction.held_tool.is_some(), "CursorLeave clears pen button suppression");
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false , position: None }).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener {
            menu: new_id,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.tertiary".into() },
        },
    }).unwrap();
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None },
    }).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: true , position: None }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.opener_page.is_none());
    s.dispatch(UiAction::CloseSettings).unwrap();
    s.input(UiInput::CursorLeave).unwrap();
    s.set_quick_menu_canvas_pointer(Some([300.0, 300.0]));
    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: true , position: None }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(new_id), "pen button works after leave without release");
    s.input(UiInput::PenButton { button: PenButton::Tertiary, pressed: false , position: None }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener { menu: STARTER_QUICK_MENU_ID, opener: QuickMenuOpener::RightClick },
    }).unwrap();
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: new_id, replace: None },
    }).unwrap();
    let rc_down = s.input(UiInput::Pointer {
        id: 1,
        phase: ContactPhase::Down,
        kind: PointerKind::Mouse,
        button: PointerButton::Secondary,
        position: [300.0, 300.0],
        time_ns: 1,
    }).unwrap();
    assert!(rc_down.handled);
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(new_id));
    s.dispatch(UiAction::CloseSettings).unwrap();
    let rc_up = s.input(UiInput::Pointer {
        id: 1,
        phase: ContactPhase::Up,
        kind: PointerKind::Mouse,
        button: PointerButton::Secondary,
        position: [300.0, 300.0],
        time_ns: 2,
    }).unwrap();
    assert!(rc_up.handled);
    assert!(!s.quick_menu_is_open(), "release of captured right-click never opens the quick menu");
}

#[test]
fn holding_captured_key_past_repeat_does_not_open_settings_search() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID },
    }).unwrap();
    s.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None },
    }).unwrap();

    let key = |pressed, repeat| UiInput::Key {
        key: "k".into(),
        latin: None,
        pressed,
        repeat,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    };
    let down = s.input(key(true, false)).unwrap();
    assert!(down.handled);
    assert!(s.preferences().unwrap().quick_menus.opener_page.is_none());
    let rep1 = s.input(key(true, true)).unwrap();
    let rep2 = s.input(key(true, true)).unwrap();
    assert!(rep1.handled && rep2.handled);
    let up = s.input(key(false, false)).unwrap();
    assert!(up.handled);

    let prefs = s.preferences().unwrap();
    assert!(!prefs.showing_results && !prefs.searching && prefs.query.is_empty());
    assert!(prefs.quick_menus.detail.unwrap().openers.iter().any(|o| matches!(&o.opener, QuickMenuOpener::Key { chord } if chord.key == "k")));

    let fresh = s.input(key(true, false)).unwrap();
    assert!(fresh.handled);
    let _ = s.input(key(false, false)).unwrap();
    let after = s.preferences().unwrap();
    assert!(after.showing_results && after.query == "k");
}

#[test]
fn highlight_tokens_keep_increasing_after_closing_and_reopening_preferences() {
    let mut s = session(Platform::Gtk);
    let open_detail = |s: &mut UiSession<Recorder>| {
        s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID },
        }).unwrap();
    };
    let press = |s: &mut UiSession<Recorder>, k: &str| {
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None },
        }).unwrap();
        let _ = s.input(UiInput::Key { key: k.into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        let _ = s.input(UiInput::Key { key: k.into(), latin: None, pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    };

    open_detail(&mut s);
    press(&mut s, "k");
    let first = s.preferences().unwrap().quick_menus.detail.unwrap().openers
        .iter().find_map(|o| o.highlight).expect("first highlight token");

    s.dispatch(UiAction::CloseSettings).unwrap();
    open_detail(&mut s);
    press(&mut s, "l");
    let second = s.preferences().unwrap().quick_menus.detail.unwrap().openers
        .iter().find_map(|o| o.highlight).expect("second highlight token");
    assert!(second > first, "highlight token must keep increasing after reopen ({second} <= {first})");
}

#[test]
fn quick_menu_reorder_tabs_ignores_unknown_keeps_missing_by_neighbour_and_confirms_noop() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let menu_id = s.state.settings.effective_quick_menus().last().unwrap().id;
    for panel in [Panel::Color, Panel::Navigator, Panel::Palettes] {
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddTab { menu: menu_id, tab: QuickMenuNewTab::Panel { panel } },
        }).unwrap();
    }
    let a = QuickMenuTabKey::Panel { panel: Panel::Layers };
    let b = QuickMenuTabKey::Panel { panel: Panel::Color };
    let c = QuickMenuTabKey::Panel { panel: Panel::Navigator };
    let d = QuickMenuTabKey::Panel { panel: Panel::Palettes };
    let unknown = QuickMenuTabKey::Panel { panel: Panel::Histogram };

    let change = s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReorderTabs { menu: menu_id, order: vec![c, unknown, a, d] },
    }).unwrap();
    assert_ne!(change.regions & crate::regions::SETTINGS, 0);
    let keys = |s: &UiSession<Recorder>| -> Vec<QuickMenuTabKey> {
        s.state.settings.effective_quick_menus()
            .iter().find(|m| m.id == menu_id).unwrap()
            .tabs.iter().map(QuickMenuTab::key).collect()
    };
    assert_eq!(keys(&s), vec![c, a, b, d], "unknown ignored and missing tab B kept next to its neighbour A");

    let noop = s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReorderTabs { menu: menu_id, order: vec![c, a, b, d] },
    }).unwrap();
    assert_ne!(noop.regions & crate::regions::SETTINGS, 0, "no-op reorder still confirms so the grid stops waiting");
    assert_eq!(keys(&s), vec![c, a, b, d]);
}

#[test]
fn stale_replace_never_unbinds_a_new_owner_for_shortcuts_and_openers() {
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::KeyboardShortcuts);
    let undo_id = CommandId::Undo.shortcut_id();
    let redo_id = CommandId::Redo.shortcut_id();
    let eraser_id = CommandId::Eraser.shortcut_id();
    let undo_key = s.state.settings.keys(&undo_id)[0].clone();

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: redo_id.clone() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: undo_key.clone() } }).unwrap();
    let first_capture = s.preferences().unwrap().capture.unwrap();
    assert_eq!(first_capture.conflict.as_deref(), Some("Undo"));
    let stale_replace = first_capture.confirm_action();

    let mut external = s.state.settings.clone();
    external.shortcuts.insert(undo_id.clone(), Vec::new());
    external.shortcuts.insert(eraser_id.clone(), vec![undo_key.clone()]);
    s.dispatch(UiAction::RestoreSettings { settings: Box::new(external) }).unwrap();

    s.dispatch(UiAction::Preferences { action: stale_replace.clone() }).unwrap();
    assert!(s.state.settings.keys(&eraser_id).contains(&undo_key));
    assert!(!s.state.settings.keys(&redo_id).contains(&undo_key));
    let refreshed = s.preferences().unwrap().capture.expect("capture remains open with new owner");
    assert_eq!(refreshed.conflict.as_deref(), Some("Eraser"));

    let mut freed = s.state.settings.clone();
    freed.shortcuts.insert(eraser_id.clone(), Vec::new());
    s.dispatch(UiAction::RestoreSettings { settings: Box::new(freed) }).unwrap();
    s.dispatch(UiAction::Preferences { action: stale_replace }).unwrap();
    assert!(s.preferences().unwrap().capture.is_none());
    assert!(s.state.settings.keys(&redo_id).contains(&undo_key));

    let mut q = session(Platform::Gtk);
    q.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
    q.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
    }).unwrap();
    let menu_b = q.state.settings.effective_quick_menus().last().unwrap().id;
    q.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    q.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Navigator } },
    }).unwrap();
    let menu_c = q.state.settings.effective_quick_menus().last().unwrap().id;
    q.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();

    q.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: menu_b, replace: None },
    }).unwrap();
    let y = KeyChord::new("y", Modifiers::default());
    q.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: y.clone() } }).unwrap();
    let stale_key = q.preferences().unwrap().capture.unwrap().confirm_action();
    let mut moved_y = q.state.settings.clone();
    let _ = moved_y.set_quick_menu_opener(menu_c, QuickMenuOpener::Key { chord: y.clone() }, None, true, Platform::Gtk, None, &english);
    q.dispatch(UiAction::RestoreSettings { settings: Box::new(moved_y) }).unwrap();
    q.dispatch(UiAction::Preferences { action: stale_key }).unwrap();
    assert_eq!(q.state.settings.quick_menu_for_key(&y, Platform::Gtk), Some(menu_c));
    assert!(q.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail.contains("Navigator"));

    q.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: menu_b,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.primary".into() },
        },
    }).unwrap();
    let stale_pen = q.preferences().unwrap().capture.unwrap().confirm_action();
    let mut changed_pen = q.state.settings.clone();
    changed_pen.pen_buttons.insert(
        "pen.button.primary".into(),
        [(ToolCategory::Drawing, CommandId::Hand.shortcut_id())].into_iter().collect(),
    );
    q.dispatch(UiAction::RestoreSettings { settings: Box::new(changed_pen) }).unwrap();
    q.dispatch(UiAction::Preferences { action: stale_pen.clone() }).unwrap();
    assert_eq!(q.state.settings.quick_menu_for_gesture("pen.button.primary", Platform::Gtk), None);
    assert!(q.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail.contains("Pan"));
    let mut freed_pen = q.state.settings.clone();
    freed_pen.pen_buttons.insert("pen.button.primary".into(), Default::default());
    q.dispatch(UiAction::RestoreSettings { settings: Box::new(freed_pen) }).unwrap();
    q.dispatch(UiAction::Preferences { action: stale_pen }).unwrap();
    assert_eq!(q.state.settings.quick_menu_for_gesture("pen.button.primary", Platform::Gtk), Some(menu_b));

    q.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginQuickMenuOpener { menu: menu_b, replace: None },
    }).unwrap();
    q.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener {
            menu: menu_b,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() },
        },
    }).unwrap();
    let stale_tap = q.preferences().unwrap().capture.unwrap().confirm_action();
    let mut moved_tap = q.state.settings.clone();
    moved_tap.gestures.insert("touch.tap.2".into(), CommandId::Redo.shortcut_id());
    q.dispatch(UiAction::RestoreSettings { settings: Box::new(moved_tap) }).unwrap();
    q.dispatch(UiAction::Preferences { action: stale_tap }).unwrap();
    assert_eq!(q.state.settings.gesture_binding("touch.tap.2"), CommandId::Redo.shortcut_id());
    assert_eq!(q.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail, "Now used for Redo");

    q.dispatch(UiAction::Preferences {
        action: PreferenceAction::PickQuickMenuOpener { menu: menu_b, opener: QuickMenuOpener::RightClick },
    }).unwrap();
    let stale_rc = q.preferences().unwrap().capture.unwrap().confirm_action();
    let mut moved_rc = q.state.settings.clone();
    let _ = moved_rc.set_quick_menu_opener(menu_c, QuickMenuOpener::RightClick, None, true, Platform::Gtk, None, &english);
    q.dispatch(UiAction::RestoreSettings { settings: Box::new(moved_rc) }).unwrap();
    q.dispatch(UiAction::Preferences { action: stale_rc }).unwrap();
    assert_eq!(q.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(menu_c));
    assert!(q.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().detail.contains("Navigator"));
}

#[test]
fn undo_restores_menu_right_click_when_essentials_only_holds_it_as_default() {
    let english = Localizer::shared(UiLanguage::English);
    let setup = || {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } },
        }).unwrap();
        let menu_b = s.state.settings.effective_quick_menus().last().unwrap().id;
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddOpener { menu: menu_b, opener: QuickMenuOpener::RightClick, replace: true },
        }).unwrap();
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
        assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(menu_b));
        (s, menu_b)
    };

    let (mut s, menu_b) = setup();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener { menu: menu_b, opener: QuickMenuOpener::RightClick },
    }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    let notice_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(menu_b));

    let (mut s, menu_b) = setup();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: menu_b } }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    let notice_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(menu_b));

    let (mut s, menu_b) = setup();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Navigator } },
    }).unwrap();
    let menu_c = s.state.settings.effective_quick_menus().last().unwrap().id;
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener { menu: menu_b, opener: QuickMenuOpener::RightClick },
    }).unwrap();
    let notice_id = s.state.notice.as_ref().unwrap().id;
    let mut external = s.state.settings.clone();
    let _ = external.set_quick_menu_opener(menu_c, QuickMenuOpener::RightClick, None, true, Platform::Gtk, None, &english);
    s.dispatch(UiAction::RestoreSettings { settings: Box::new(external) }).unwrap();
    s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(menu_c));

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) },
        },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
    let notice_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_right_click(Platform::Gtk), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.state.settings.quick_menu_for_key(&KeyChord::new("y", Modifiers::default()), Platform::Gtk), None);
}

#[test]
fn names_the_app_gave_quick_menu_toolbars_follow_the_language_after_an_edit() {
    let [english, german] = [UiLanguage::English, UiLanguage::German].map(Localizer::shared);
    let fresh = Settings::default().effective_quick_menus()[0].row_title(&german);
    assert_eq!(fresh, "Grundlagen, Werkzeugsatz, Werkzeuge, Farbe, Paletten");
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SetTabSize { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuTabKey::Toolbar { id: 1 }, size: Some([300., 300.]) },
    }).unwrap();
    let edited = Settings::restore(&serde_json::to_string(&s.state.settings).unwrap());
    assert!(edited.quick_menus.is_some());
    assert_eq!(edited.effective_quick_menus()[0].row_title(&english), "Essentials, Tool Set, Tools, Color, Palettes");
    assert_eq!(edited.effective_quick_menus()[0].row_title(&german), fresh);
    let panels = edited.project_quick_menu_panels(&german);
    assert_eq!(panels.iter().map(|panel| panel.title_localized(&german)).collect::<Vec<_>>(), ["Grundlagen", "Werkzeuge"]);
}

#[test]
fn quick_menu_while_held_session_lifecycle_keys_pen_buttons_picks_and_cancels() {
    let key_input = |key: &str, pressed: bool, modifiers: Modifiers| UiInput::Key {
        key: key.into(),
        latin: None,
        pressed,
        repeat: false,
        modifiers,
        editing: false,
        divider: None,
    };
    let toggle_while_held = |s: &mut UiSession<Recorder>, menu: u32, opener: QuickMenuOpener, on: bool| {
        invoke(s, CommandId::QuickMenus);
        s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu, replace: Some(opener) } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu, while_held: on } }).unwrap();
        s.dispatch(UiAction::CloseSettings).unwrap();
    };

    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.set_quick_menu_canvas_pointer(Some([400.0, 300.0]));
    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    let pen1 = QuickMenuOpener::Gesture { trigger: "pen.button.primary".into() };
    let pen2 = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
    let pen3 = QuickMenuOpener::Gesture { trigger: "pen.button.tertiary".into() };

    for opener in [&y, &pen2] {
        assert!(!s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, opener, Platform::Gtk));
    }
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddOpener { menu: COLOR_QUICK_MENU_ID, opener: pen1.clone(), replace: true } }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddOpener { menu: LAYERS_QUICK_MENU_ID, opener: pen3.clone(), replace: true } }).unwrap();
    assert!(!s.state.settings.quick_menu_opener_while_held(COLOR_QUICK_MENU_ID, &pen1, Platform::Gtk));
    assert!(!s.state.settings.quick_menu_opener_while_held(LAYERS_QUICK_MENU_ID, &pen3, Platform::Gtk));

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    for (button, expected_menu) in [
        (PenButton::Primary, COLOR_QUICK_MENU_ID),
        (PenButton::Secondary, STARTER_QUICK_MENU_ID),
        (PenButton::Tertiary, LAYERS_QUICK_MENU_ID),
    ] {
        s.input(UiInput::PenButton { button, pressed: true , position: None }).unwrap();
        assert_eq!(s.open_quick_menu_id(), Some(expected_menu));
        s.input(UiInput::PenButton { button, pressed: false , position: None }).unwrap();
        assert_eq!(s.open_quick_menu_id(), Some(expected_menu));
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    }

    toggle_while_held(&mut s, STARTER_QUICK_MENU_ID, y.clone(), true);
    toggle_while_held(&mut s, STARTER_QUICK_MENU_ID, pen2.clone(), true);
    toggle_while_held(&mut s, COLOR_QUICK_MENU_ID, pen1.clone(), true);
    toggle_while_held(&mut s, LAYERS_QUICK_MENU_ID, pen3.clone(), true);

    let before_brush = s.state.brush.preset;
    let before_tool = s.layer_interaction.tool;
    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.quick_menu_observe_pointer([420.0, 320.0]);
    let rel = s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert!(rel.handled);
    assert_eq!(s.open_quick_menu_id(), None);
    assert_eq!((s.state.brush.preset, s.layer_interaction.tool), (before_brush, before_tool));

    for (button, expected_menu) in [
        (PenButton::Primary, COLOR_QUICK_MENU_ID),
        (PenButton::Secondary, STARTER_QUICK_MENU_ID),
        (PenButton::Tertiary, LAYERS_QUICK_MENU_ID),
    ] {
        s.input(UiInput::PenButton { button, pressed: true , position: None }).unwrap();
        assert_eq!(s.open_quick_menu_id(), Some(expected_menu));
        let rel = s.input(UiInput::PenButton { button, pressed: false , position: None }).unwrap();
        assert!(rel.handled);
        assert_eq!(s.open_quick_menu_id(), None);
    }

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    let eraser_tile = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID)).unwrap()
        .tiles().iter().find(|t| t.control == ToolbarControl::Command { command: CommandId::Eraser }).unwrap().id;
    s.dispatch(UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID), tile: eraser_tile }).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);
    assert!(s.command(CommandId::Eraser).selected);
    let after_pick_rel = s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert!(!after_pick_rel.handled);
    assert_eq!(s.open_quick_menu_id(), None);
    assert!(s.command(CommandId::Eraser).selected);

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color, top_left: None } }).unwrap();
    let picked = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.2, 0.7, 0.4, 1.0]).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Foreground, color: picked } }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.dispatch(UiAction::SetBrushSize { value: 42.0 }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);
    assert_eq!(s.state.colors.foreground, picked);
    assert!((s.state.brush.diameter - 42.0).abs() < 0.01);

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID), top_left: None } }).unwrap();
    s.dispatch(UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID), tile: eraser_tile }).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);
    let rc_down = UiInput::Pointer { id: 9, phase: ContactPhase::Down, kind: PointerKind::Mouse, button: PointerButton::Secondary, position: [400.0, 300.0], time_ns: 10 };
    let rc_up = UiInput::Pointer { id: 9, phase: ContactPhase::Up, kind: PointerKind::Mouse, button: PointerButton::Secondary, position: [400.0, 300.0], time_ns: 20 };
    s.input(rc_down).unwrap();
    s.input(rc_up).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: false , position: None }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("q", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(UiInput::Blur).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);

    s.input(key_input("y", true, Modifiers::default())).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(UiInput::ReleaseKeys).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true , position: None }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(UiInput::Blur).unwrap();
    assert_eq!(s.open_quick_menu_id(), None);

    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::EditTools { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID } },
    }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    s.input(key_input("y", false, Modifiers::default())).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: false , position: None }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
}

#[test]
fn quick_menu_while_held_preferences_saving_conflicts_and_lenient_load() {
    let key_input = |key: &str, pressed: bool| UiInput::Key {
        key: key.into(),
        latin: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    };
    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    let pen2 = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
    let tap2 = QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() };

    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(y.clone()) } }).unwrap();
    let page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(!page.while_held && page.while_held_enabled);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
    let starter = s.state.settings.quick_menus.as_ref().unwrap().iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap();
    assert!(starter.openers.is_none());
    assert_eq!(starter.while_held, vec![y.clone()]);
    assert!(s.state.settings.can_restore_starter(Platform::Gtk));
    assert!(s.preferences().unwrap().quick_menus.opener_page.unwrap().while_held);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    let detail = s.preferences().unwrap().quick_menus.detail.unwrap();
    assert_eq!(detail.openers.iter().find(|o| o.opener == y).unwrap().detail, "While held");
    assert_eq!(detail.openers.iter().find(|o| o.opener == pen2).unwrap().detail, "");

    let saved = serde_json::to_string(&s.state.settings).unwrap();
    let reloaded = Settings::restore(&saved);
    assert!(reloaded.quick_menus.as_ref().unwrap()[0].openers.is_none());
    assert!(reloaded.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &y, Platform::Gtk));
    assert!(!reloaded.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &pen2, Platform::Gtk));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(y.clone()) } }).unwrap();
    assert!(s.preferences().unwrap().quick_menus.opener_page.unwrap().while_held);
    s.input(key_input("f6", true)).unwrap();
    s.input(key_input("f6", false)).unwrap();
    let f6 = QuickMenuOpener::Key { chord: KeyChord::new("f6", Modifiers::default()) };
    assert!(!s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &y, Platform::Gtk));
    assert!(s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &f6, Platform::Gtk));
    let starter = s.state.settings.quick_menus.as_ref().unwrap().iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap();
    assert!(!starter.while_held.contains(&y));

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveOpener { menu: STARTER_QUICK_MENU_ID, opener: f6.clone() } }).unwrap();
    let starter = s.state.settings.quick_menus.as_ref().unwrap().iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap();
    assert!(starter.while_held.is_empty());
    let undo_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: undo_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &f6, Platform::Gtk));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    let add_page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(!add_page.while_held && add_page.while_held_enabled);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
    s.input(key_input("f7", true)).unwrap();
    s.input(key_input("f7", false)).unwrap();
    let f7 = QuickMenuOpener::Key { chord: KeyChord::new("f7", Modifiers::default()) };
    assert!(s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &f7, Platform::Gtk));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
    s.input(key_input("b", true)).unwrap();
    s.input(key_input("b", false)).unwrap();
    let conflict_page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(conflict_page.conflict.is_some() && conflict_page.while_held && conflict_page.while_held_enabled);
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    s.dispatch(UiAction::Preferences { action: confirm }).unwrap();
    let b = QuickMenuOpener::Key { chord: KeyChord::new("b", Modifiers::default()) };
    assert!(s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &b, Platform::Gtk));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::PickQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, opener: tap2.clone() } }).unwrap();
    let tap_conflict = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(tap_conflict.conflict.is_some() && !tap_conflict.while_held && !tap_conflict.while_held_enabled);
    let confirm_tap = s.preferences().unwrap().capture.unwrap().confirm_action();
    s.dispatch(UiAction::Preferences { action: confirm_tap }).unwrap();
    assert!(!s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &tap2, Platform::Gtk));

    for non_holdable in [QuickMenuOpener::RightClick, tap2.clone()] {
        s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(non_holdable.clone()) } }).unwrap();
        let page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
        assert!(!page.while_held && !page.while_held_enabled);
        s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
        assert!(!s.state.settings.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &non_holdable, Platform::Gtk));
        s.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    }

    let mut ipad = session(Platform::Ios);
    ipad.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::ShowToolPalette,
            squeeze: PencilPreferredAction::SwitchEraser,
        },
    }).unwrap();
    let pencil_dt = QuickMenuOpener::Gesture { trigger: PENCIL_DOUBLE_TAP_TRIGGER.into() };
    ipad.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddOpener { menu: STARTER_QUICK_MENU_ID, opener: pencil_dt.clone(), replace: true } }).unwrap();
    invoke(&mut ipad, CommandId::QuickMenus);
    ipad.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    ipad.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(pencil_dt.clone()) } }).unwrap();
    let pencil_page = ipad.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert!(!pencil_page.while_held && !pencil_page.while_held_enabled);

    let mut old_json: serde_json::Value = serde_json::from_str(&saved).unwrap();
    old_json["quick_menus"][0].as_object_mut().unwrap().remove("while_held");
    let from_old = Settings::restore(&old_json.to_string());
    assert!(from_old.quick_menus.as_ref().unwrap()[0].while_held.is_empty());
    assert!(!from_old.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &y, Platform::Gtk));

    let mut damaged_json: serde_json::Value = serde_json::from_str(&saved).unwrap();
    damaged_json["quick_menus"][0]["while_held"] = serde_json::json!([
        "broken",
        { "kind": "right_click" },
        { "kind": "gesture", "trigger": "touch.tap.2" },
        { "kind": "key", "chord": { "key": "f9" } },
        { "kind": "key", "chord": { "key": "y" } }
    ]);
    let from_damaged = Settings::restore(&damaged_json.to_string());
    let f9 = QuickMenuOpener::Key { chord: KeyChord::new("f9", Modifiers::default()) };
    assert!(from_damaged.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &y, Platform::Gtk));
    assert!(!from_damaged.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &f9, Platform::Gtk));
    assert!(!from_damaged.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &QuickMenuOpener::RightClick, Platform::Gtk));
    assert!(!from_damaged.quick_menu_opener_while_held(STARTER_QUICK_MENU_ID, &tap2, Platform::Gtk));
}

#[test]
fn quick_menu_and_held_tools_are_mutually_exclusive_in_both_orders() {
    let key_ev = |s: &mut UiSession<Recorder>, k: &str, pressed: bool, repeat: bool, modifiers: Modifiers| {
        s.input(UiInput::Key { key: k.into(), latin: None, pressed, repeat, modifiers, editing: false, divider: None }).unwrap()
    };
    let pen_btn = |s: &mut UiSession<Recorder>, button: PenButton, pressed: bool, position: Option<[f32; 2]>| {
        s.input(UiInput::PenButton { button, pressed, position }).unwrap()
    };

    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let initial_brush = s.state.brush.preset;
    let initial_color = s.state.colors.foreground;

    pen_btn(&mut s, PenButton::Secondary, true, None);
    pen_btn(&mut s, PenButton::Secondary, false, None);
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    pen_btn(&mut s, PenButton::Primary, true, None);
    assert!(!s.quick_menu_is_open(), "pen button 1 closes open quick menu");
    assert!(s.command(CommandId::Eyedropper).selected, "Sample Color starts immediately");
    assert_eq!(s.state.brush.preset, initial_brush, "no quick menu tile was picked");
    pen_btn(&mut s, PenButton::Primary, false, None);
    assert!(!s.command(CommandId::Eyedropper).selected);

    pen_btn(&mut s, PenButton::Primary, true, None);
    assert!(s.command(CommandId::Eyedropper).selected);
    let mut hover = event(&s, 1, PenPhase::Hover, 0.);
    hover.surface_position = layer_core::Point { x: 400., y: 300. };
    s.cursor_input(Some(hover));
    s.frame(2, 2).unwrap();
    pen_btn(&mut s, PenButton::Secondary, true, None);
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    assert!(!s.command(CommandId::Eyedropper).selected, "opening quick menu ends held Sample Color");
    assert_eq!(s.state.colors.foreground, initial_color, "ending Sample Color for quick menu never picks");
    pen_btn(&mut s, PenButton::Primary, false, Some([400., 300.]));
    s.frame(3, 3).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "releasing suppressed button 1 keeps menu open");
    assert_eq!(s.state.colors.foreground, initial_color, "releasing suppressed button 1 never picks");
    pen_btn(&mut s, PenButton::Secondary, false, None);
    pen_btn(&mut s, PenButton::Primary, true, None);
    assert!(!s.quick_menu_is_open(), "fresh button 1 press after release closes menu and starts Sample Color");
    assert!(s.command(CommandId::Eyedropper).selected);
    pen_btn(&mut s, PenButton::Primary, false, None);

    let open_y = |s: &mut UiSession<Recorder>| {
        key_ev(s, "y", true, false, Modifiers::default());
        key_ev(s, "y", false, false, Modifiers::default());
        assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    };

    open_y(&mut s);
    key_ev(&mut s, "Alt", true, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.quick_menu_is_open() && s.command(CommandId::Eyedropper).selected);
    key_ev(&mut s, "y", true, false, Modifiers { alt: true, ..Default::default() });
    key_ev(&mut s, "y", false, false, Modifiers { alt: true, ..Default::default() });
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    assert!(!s.command(CommandId::Eyedropper).selected, "opening menu ends Alt Sample Color without picking");
    assert_eq!(s.state.colors.foreground, initial_color);
    key_ev(&mut s, "f1", true, false, Modifiers { alt: true, ..Default::default() });
    key_ev(&mut s, "f1", false, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.command(CommandId::Eyedropper).selected, "Alt stays off across later sync_modifier_keys");
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "Alt", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));

    let space_reply = key_ev(&mut s, " ", true, false, Modifiers::default());
    assert!(!s.quick_menu_is_open(), "Space closes quick menu");
    assert_eq!(s.navigation_mode(), Some(NavigationMode::Pan));
    assert!(space_reply.pan_cursor);
    key_ev(&mut s, "y", true, false, Modifiers::default());
    key_ev(&mut s, "y", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.navigation_mode(), None, "opening menu ends Space pan");
    key_ev(&mut s, " ", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));

    for (keys, expected) in [
        (vec![("Control", Modifiers { command: true, ..Default::default() }), (" ", Modifiers { command: true, ..Default::default() })], NavigationMode::Zoom),
        (vec![("Shift", Modifiers { shift: true, ..Default::default() }), (" ", Modifiers { shift: true, ..Default::default() })], NavigationMode::Rotate),
        (vec![("Alt", Modifiers { alt: true, ..Default::default() }), (" ", Modifiers { alt: true, ..Default::default() })], NavigationMode::ZoomOut),
        (vec![("Control", Modifiers { command: true, ..Default::default() }), ("Alt", Modifiers { command: true, alt: true, ..Default::default() })], NavigationMode::BrushSize),
        (vec![("Control", Modifiers { command: true, ..Default::default() }), ("Shift", Modifiers { command: true, shift: true, ..Default::default() })], NavigationMode::PickLayer),
        (vec![("h", Modifiers::default())], NavigationMode::Pan),
        (vec![("z", Modifiers::default())], NavigationMode::Zoom),
        (vec![("r", Modifiers::default())], NavigationMode::Rotate),
    ] {
        if !s.quick_menu_is_open() { open_y(&mut s); }
        for (k, m) in &keys {
            key_ev(&mut s, k, true, false, *m);
        }
        assert!(!s.quick_menu_is_open(), "{keys:?} closes quick menu");
        assert_eq!(s.navigation_mode(), Some(expected), "{keys:?} starts {expected:?}");
        for (k, _) in keys.iter().rev() {
            key_ev(&mut s, k, false, false, Modifiers::default());
        }
        if s.layer_interaction.tool != LayerCanvasTool::Paint {
            invoke(&mut s, CommandId::Brush);
        }
    }

    key_ev(&mut s, "Alt", true, false, Modifiers { alt: true, ..Default::default() });
    key_ev(&mut s, " ", true, false, Modifiers { alt: true, ..Default::default() });
    assert_eq!(s.navigation_mode(), Some(NavigationMode::ZoomOut));
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    assert_eq!(s.navigation_mode(), None);
    key_ev(&mut s, " ", false, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.command(CommandId::Eyedropper).selected, "lifting Space from suppressed Alt+Space does not re-arm Alt");
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "Alt", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));

    key_ev(&mut s, "Shift", true, false, Modifiers { shift: true, ..Default::default() });
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "Shift alone keeps quick menu open");
    assert_eq!(s.navigation_mode(), None, "Shift alone starts no straight line while menu is open");
    assert!(s.interaction.modifiers.shift, "Shift stays active for fine slider adjustment");
    key_ev(&mut s, "Shift", false, false, Modifiers::default());
    assert!(!s.interaction.modifiers.shift);

    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    let pen2 = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    invoke(&mut s, CommandId::QuickMenus);
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    for opener in [y.clone(), pen2.clone()] {
        s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(opener) } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::CancelShortcut }).unwrap();
    }
    s.dispatch(UiAction::CloseSettings).unwrap();
    key_ev(&mut s, "y", true, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "Alt", true, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.quick_menu_is_open() && s.command(CommandId::Eyedropper).selected);
    key_ev(&mut s, "y", false, false, Modifiers { alt: true, ..Default::default() });
    assert!(s.command(CommandId::Eyedropper).selected, "releasing old held opener never closes replacement tool");
    key_ev(&mut s, "Alt", false, false, Modifiers::default());

    key_ev(&mut s, "y", true, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "c", true, false, Modifiers { shift: true, ..Default::default() });
    key_ev(&mut s, "c", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(COLOR_QUICK_MENU_ID));
    key_ev(&mut s, "y", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(COLOR_QUICK_MENU_ID), "releasing old held opener never closes replacement menu");
    key_ev(&mut s, "Escape", true, false, Modifiers::default());
    key_ev(&mut s, "Escape", false, false, Modifiers::default());
    assert!(!s.quick_menu_is_open());

    let alt_q = QuickMenuOpener::Key { chord: KeyChord::new("q", Modifiers { alt: true, ..Default::default() }) };
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddOpener { menu: STARTER_QUICK_MENU_ID, opener: alt_q, replace: true } }).unwrap();
    key_ev(&mut s, "Alt", true, false, Modifiers { alt: true, ..Default::default() });
    assert!(s.command(CommandId::Eyedropper).selected);
    key_ev(&mut s, "q", true, false, Modifiers { alt: true, ..Default::default() });
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "Alt+Q chord opens menu");
    assert!(!s.command(CommandId::Eyedropper).selected, "Alt+Q ends held Alt Sample Color without picking");
    assert_eq!(s.state.colors.foreground, initial_color);
    key_ev(&mut s, "q", false, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.command(CommandId::Eyedropper).selected, "lifting Q keeps Alt suppressed until Alt lifts");
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "Alt", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "Alt", true, false, Modifiers { alt: true, ..Default::default() });
    assert!(!s.quick_menu_is_open() && s.command(CommandId::Eyedropper).selected);
    key_ev(&mut s, "Alt", false, false, Modifiers::default());
}

#[test]
fn quick_menu_action_shortcuts_pencil_gestures_and_sizes_page_follow_tile_closing_rules() {
    let key_ev = |s: &mut UiSession<Recorder>, k: &str, pressed: bool, repeat: bool, modifiers: Modifiers| {
        s.input(UiInput::Key { key: k.into(), latin: None, pressed, repeat, modifiers, editing: false, divider: None }).unwrap()
    };

    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let open = |s: &mut UiSession<Recorder>| {
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
        assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    };

    open(&mut s);
    key_ev(&mut s, "z", true, false, Modifiers { command: true, ..Default::default() });
    key_ev(&mut s, "z", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "disabled Ctrl+Z keeps menu open");

    key_ev(&mut s, "b", true, true, Modifiers::default());
    key_ev(&mut s, "b", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "repeat B does nothing");
    key_ev(&mut s, "b", true, false, Modifiers::default());
    key_ev(&mut s, "b", false, false, Modifiers::default());
    assert!(!s.quick_menu_is_open(), "B closes menu");

    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    assert!(s.command(CommandId::Undo).enabled);
    open(&mut s);
    key_ev(&mut s, "z", true, true, Modifiers { command: true, ..Default::default() });
    key_ev(&mut s, "z", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "repeat Ctrl+Z does nothing while menu is open");
    key_ev(&mut s, "z", true, false, Modifiers { command: true, ..Default::default() });
    key_ev(&mut s, "z", false, false, Modifiers::default());
    assert!(!s.quick_menu_is_open(), "enabled Ctrl+Z closes menu and runs Undo");

    open(&mut s);
    let size_before = s.state.brush.diameter;
    key_ev(&mut s, "]", true, false, Modifiers::default());
    key_ev(&mut s, "]", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "] keeps quick menu open");
    assert!(s.state.brush.diameter > size_before);
    let size_after_inc = s.state.brush.diameter;
    key_ev(&mut s, "[", true, false, Modifiers::default());
    key_ev(&mut s, "[", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "[ keeps quick menu open");
    assert!(s.state.brush.diameter < size_after_inc);

    s.state.settings.shortcuts.insert("opacity.50".into(), vec![KeyChord::new("f4", Modifiers::default())]);
    key_ev(&mut s, "f4", true, false, Modifiers::default());
    key_ev(&mut s, "f4", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "strength/opacity key keeps menu open");
    assert!((s.state.brush.opacity - 0.5).abs() < 1e-3);

    key_ev(&mut s, "d", true, false, Modifiers::default());
    key_ev(&mut s, "d", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "color reset keeps menu open");

    key_ev(&mut s, "x", true, false, Modifiers::default());
    key_ev(&mut s, "x", false, false, Modifiers::default());
    assert!(!s.quick_menu_is_open(), "Swap Colors closes menu like the Swap Colors tile");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::Panel { panel: Panel::Sizes } } }).unwrap();
    s.state.settings.shortcuts.insert("size.10".into(), vec![KeyChord::new("f5", Modifiers::default())]);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Sizes }), origin: None } }).unwrap();
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID));
    key_ev(&mut s, "]", true, false, Modifiers::default());
    key_ev(&mut s, "]", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "step size key keeps menu open on Sizes page");
    key_ev(&mut s, "f5", true, false, Modifiers::default());
    key_ev(&mut s, "f5", false, false, Modifiers::default());
    assert_eq!(s.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "direct size shortcut keeps menu open on Sizes page");
    assert!((s.state.brush.diameter - 10.0).abs() < 1e-3);
    s.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
    assert!(!s.quick_menu_is_open(), "picking a preset tile on the Sizes page still closes the menu");

    let mut ipad = session(Platform::Ios);
    ipad.frame(1, 1).unwrap();
    ipad.input(UiInput::PencilSettings {
        settings: PencilSettings { double_tap: PencilPreferredAction::SwitchEraser, squeeze: PencilPreferredAction::ShowToolPalette },
    }).unwrap();
    ipad.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    ipad.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert!(!ipad.quick_menu_is_open() && ipad.command(CommandId::Eraser).selected, "Pencil double tap SwitchEraser closes menu");

    ipad.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), "command.Brush".into());
    ipad.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    ipad.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert!(!ipad.quick_menu_is_open() && !ipad.command(CommandId::Eraser).selected, "Pencil double tap Brush action closes menu");

    ipad.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), "tool_setting.size.increase".into());
    ipad.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: None } }).unwrap();
    let ipad_size = ipad.state.brush.diameter;
    ipad.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert_eq!(ipad.open_quick_menu_id(), Some(STARTER_QUICK_MENU_ID), "Pencil double tap size step keeps menu open");
    assert!(ipad.state.brush.diameter > ipad_size);
}
