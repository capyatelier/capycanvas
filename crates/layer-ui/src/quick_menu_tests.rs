#[test]
fn quick_menu_starter_has_five_tabs_nine_tiles_and_paint_tools_without_color_or_dividers() {
    let english = Localizer::shared(UiLanguage::English);
    let starter = starter_quick_menu(&english);
    assert_eq!(starter.id, STARTER_QUICK_MENU_ID);
    assert!(starter.openers.is_none());
    assert_eq!(starter.tabs.len(), 5);
    assert_eq!(starter.tabs[0].title(&english), "Quick Menu");
    assert_eq!(starter.tabs[0].panel_config().unwrap().icon(), "toolbar");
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
                ToolbarControl::Color,
                ToolbarControl::Panel { panel: Panel::Brushes },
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
fn quick_menu_starter_default_openers_and_yield_rules() {
    let english = Localizer::shared(UiLanguage::English);
    let starter = starter_quick_menu(&english);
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

    let mut custom_right = Settings::default();
    let mut holds = custom_right.default_hold_keys(Platform::Gtk);
    holds.retain(|h| h.key.key != crate::RIGHT_MOUSE_BUTTON);
    custom_right.hold_keys = Some(holds);
    assert!(!custom_right.quick_menu_openers(&starter, Platform::Gtk).contains(&QuickMenuOpener::RightClick));
}

#[test]
fn quick_menu_settings_decode_leniently_and_keep_1_0_15_compat() {
    let english = Localizer::shared(UiLanguage::English);
    let released = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/settings-complete.json");
    let raw_1015 = std::fs::read_to_string(released).unwrap();
    let restored = Settings::restore(&raw_1015);
    assert!(restored.quick_menus.is_none());
    assert_eq!(restored.effective_quick_menus(&english).len(), 1);

    let empty = Settings::restore(r#"{"version":1,"quick_menus":[]}"#);
    assert_eq!(empty.quick_menus.as_deref(), Some(&[][..]));
    assert!(empty.effective_quick_menus(&english).is_empty());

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
    polluted.panels.push(starter_quick_menu(&Localizer::shared(UiLanguage::English)).tabs[0].panel_config().unwrap());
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
    assert_eq!(upper_row.action, "Quick Menu");

    let target = CommandId::Brush.shortcut_id();
    record_shortcut(&mut s, &target, "y", false);
    assert_eq!(s.preferences().unwrap().capture.unwrap().conflict.as_deref(), Some("Quick Menu"));
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
    assert_eq!(s.state.settings.quick_menu_for_key(&y, Platform::Gtk, &english), None);

    preference(&mut s, PreferenceAction::OpenPenButtonPicker { trigger: "pen.button.secondary".into(), category: None });
    preference(&mut s, PreferenceAction::ChooseAction { id: CommandId::Undo.shortcut_id() });
    assert_eq!(s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk, &english), None);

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
    assert_eq!(import_s.state.settings.effective_quick_menus(&english).len(), 2);
    assert_eq!(import_s.state.settings.quick_menu_for_key(&y, Platform::Gtk, &english), None);
    assert_eq!(import_s.state.settings.quick_menu_for_gesture("pen.button.secondary", Platform::Gtk, &english), None);
}

#[test]
fn quick_menu_tab_titles_never_widen_and_top_left_stays_fixed_across_tabs_and_phone() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) },
    }).unwrap();
    let metric_ctx = PanelMetricContext {
        generation: 1,
        scale: 1.0,
        layout_grid: 1.0,
        text_scale: 1.0,
        style: "test".into(),
    };
    let reqs = s.layout_resolve_input().panel_measurement_requests([1280.0, 800.0], &metric_ctx).unwrap();
    assert!(reqs.iter().any(|r| r.identity.panel == Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID)),
        "panel_measurement_requests includes open quick menu toolbar tabs");
    let batch = PanelMeasurementBatch::measure(
        metric_ctx,
        reqs,
        |_, width| Some(PanelBodyMeasurement { actual_width: width, content_height: 200.0, scroll: None }),
        |panel| Some(PANEL_CONTROL_METRICS.tab_widths(match panel {
            Panel::Color => 40.0,
            _ => 80.0,
        })),
    );
    s.dispatch(UiAction::MeasurePanels { measurements: batch }).unwrap();
    let drawer = s.state.customization.quick_menu.as_ref().unwrap().clone();
    let input = s.layout_resolve_input();
    let m0 = s.state.customization.drawer_measure(&drawer, &input, [1280.0, 800.0]).unwrap();
    assert_eq!(m0.placement.bounds.width, 5.0 * TAB_BAR_HEIGHT);
    assert!(m0.placement.tab_presentations.iter().all(|p| p.show_icon && !p.show_name));
    let p0 = m0.placement(&[200.0]).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color, top_left: Some([p0.bounds.x, p0.bounds.y]) },
    }).unwrap();
    let color_drawer = s.state.customization.quick_menu.as_ref().unwrap().clone();
    let m1 = s.state.customization.drawer_measure(&color_drawer, &s.layout_resolve_input(), [1280.0, 800.0]).unwrap();
    assert!(m1.placement.bounds.width > m0.placement.bounds.width);
    assert!(m1.placement.tab_presentations[3].show_name);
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
    let mouse_out = s.input(UiInput::Pointer { id: 10, phase: ContactPhase::Down, kind: PointerKind::Mouse, button: PointerButton::Primary, position: [50.0, 50.0], time_ns: 400_000_000 }).unwrap();
    assert!(mouse_out.handled && !mouse_out.paint);
    assert!(s.state.customization.quick_menu.is_none());

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 400.0]) } }).unwrap();
    let pen_out = s.input(UiInput::Pointer { id: 11, phase: ContactPhase::Down, kind: PointerKind::Pen, button: PointerButton::Primary, position: [50.0, 50.0], time_ns: 500_000_000 }).unwrap();
    assert!(pen_out.paint, "pen stroke outside quick menu closes it and paints at once");
    assert!(s.state.customization.quick_menu.is_none());
}

#[test]
fn quick_menu_hold_to_peek_repeats_child_drawer_and_escape_order() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some());

    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: true, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "key repeats are ignored");

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::ReleaseHold { source: QuickMenuHoldSource::Key { key: "y".into() }, pick: None, moved: false, held_long: false } }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "short tap without move stays open");

    let color_tile = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().iter().find(|t| t.control == ToolbarControl::Color).unwrap().id;
    s.dispatch(UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(1), tile: color_tile }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "Color tile keeps quick menu open");
    assert!(s.state.customization.drawer.is_some(), "Color tile opens child drawer");

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.customization.drawer.is_none(), "first Escape closes child drawer");
    assert!(s.state.customization.quick_menu.is_some(), "first Escape keeps quick menu open");

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.customization.quick_menu.is_none(), "second Escape closes quick menu");

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true }).unwrap();
    assert!(s.state.customization.quick_menu.is_some());
    let layers_before = s.state.layers.len();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::PenButton { button: PenButton::Secondary },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.layers.len(), layers_before + 1, "moved release picks under pointer");

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::ReleaseHold { source: QuickMenuHoldSource::PenButton { button: PenButton::Secondary }, pick: None, moved: false, held_long: true } }).unwrap();
    assert!(s.state.customization.quick_menu.is_none(), "long hold without move closes without picking");

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true }).unwrap();
    s.input(UiInput::Blur).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::PenButton { button: PenButton::Secondary },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert_eq!(s.state.layers.len(), layers_before + 1, "Blur cancels hold so nothing is picked");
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
    assert!(add_to.sections[0][0].label.contains("Quick Menu, Tool Set, Tools, Color, Palettes"));
    assert!(!add_to.sections[0][0].hint.is_empty());

    s.dispatch(add_to.sections[0][0].action.clone().unwrap()).unwrap();
    let menus = s.state.settings.effective_quick_menus(&Localizer::shared(UiLanguage::English));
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
    let english = Localizer::shared(UiLanguage::English);

    let first_tile_control = s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles()[0].control;
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: 1, tile: 1 } }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 8);
    let notice = s.state.notice.clone().expect("tile undo notice");

    let new_key = KeyChord::new("j", Modifiers::default());
    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, "command.Brush", "j", false);
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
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
    from_other_window.ensure_quick_menus_materialized(&english)[0].tabs.push(QuickMenuTab {
        content: QuickMenuTabContent::Panel { panel: Panel::Layers },
        size: None,
    });
    s.apply_settings(from_other_window).unwrap();
    assert!(s.state.settings.effective_quick_menus(&english)[0].tab_for_panel(Panel::Layers).is_some());

    s.dispatch(UiAction::Notice { id: reload_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(s.state.workspace.layout.panel(Panel::QuickMenuToolbar(1)).unwrap().tiles().len(), 9, "removed tile returns");
    assert!(s.state.settings.effective_quick_menus(&english)[0].tab_for_panel(Panel::Layers).is_some(), "tab added by another window stays");

    let y = QuickMenuOpener::Key { chord: KeyChord::new("y", Modifiers::default()) };
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveOpener { menu: STARTER_QUICK_MENU_ID, opener: y.clone() } }).unwrap();
    let opener_notice = s.state.notice.clone().expect("opener undo notice");
    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, "command.Brush", "y", false);
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
    s.dispatch(UiAction::CloseSettings).unwrap();
    s.dispatch(UiAction::Notice { id: opener_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.state.settings.keys("command.Brush").contains(&KeyChord::new("y", Modifiers::default())));
    assert!(!s.state.settings.quick_menu_keys(STARTER_QUICK_MENU_ID, Platform::Gtk, &english).contains(&KeyChord::new("y", Modifiers::default())),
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
    let english = Localizer::shared(UiLanguage::English);
    let mut settings = Settings::default();
    let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
    let mut starter = starter_quick_menu(&english);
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

    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "pen button clash opens quick menu");
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false }).unwrap();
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
fn quick_menu_saved_fields_decode_leniently() {
    let english = Localizer::shared(UiLanguage::English);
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
    let menus = restored.effective_quick_menus(&english);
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
    let english = Localizer::shared(UiLanguage::English);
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
    let restored = s.state.settings.effective_quick_menus(&english);
    assert_eq!(restored.len(), 1, "menu/toolbar IDs at or above the group bit are dropped");
    let QuickMenuTabContent::Toolbar { tiles, .. } = &restored[0].tabs[0].content else { panic!("expected toolbar") };
    assert_eq!(tiles.len(), 1, "tile IDs at or above the group bit are dropped");
    assert_eq!(tiles[0].id, 1);
    drop(restored);

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RestoreStarter }).unwrap();
    let after_restore = s.state.settings.effective_quick_menus(&english);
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
    let QuickMenuTabContent::Toolbar { tiles, .. } = &s.state.settings.effective_quick_menus(&english)[1].tabs[0].content else {
        panic!("expected toolbar");
    };
    assert_eq!(tiles.len(), 2);
    assert_eq!(tiles[1].id, 2);
}

#[test]
fn quick_menu_hold_release_matches_opening_source() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    s.input(UiInput::Key { key: "y".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_some());
    assert!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().opened_by_keyboard);
    let layers_before = s.state.layers.len();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::Key { key: "q".into() },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "unrelated key release leaves menu open");
    assert_eq!(s.state.layers.len(), layers_before, "unrelated key release never fires pick");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::Key { key: "shift".into() },
            pick: None,
            moved: false,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "modifier release leaves Y hold intact");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::Key { key: "y".into() },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.layers.len(), layers_before + 1, "original Y release still picks");

    s.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true }).unwrap();
    assert!(s.state.customization.quick_menu.is_some());
    s.input(UiInput::ReleaseKeys).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::PenButton { button: PenButton::Primary },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_some(), "key cancel and wrong pen button keep pen hold alive");
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::ReleaseHold {
            source: QuickMenuHoldSource::PenButton { button: PenButton::Secondary },
            pick: Some(Box::new(UiAction::Invoke { command: CommandId::AddLayer })),
            moved: true,
            held_long: true,
        },
    }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.layers.len(), layers_before + 2);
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
        event: ChromeEvent::Contact { position: [24.0, 200.0] },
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
    let english = Localizer::shared(UiLanguage::English);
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
    }]);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTile { menu: 1, toolbar: 1, tile: 3 } }).unwrap();
    let QuickMenuTabContent::Toolbar { tiles: after_remove, .. } = &s.state.settings.effective_quick_menus(&english)[0].tabs[0].content else {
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
    let QuickMenuTabContent::Toolbar { tiles: after_undo, .. } = &s.state.settings.effective_quick_menus(&english)[0].tabs[0].content else {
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
