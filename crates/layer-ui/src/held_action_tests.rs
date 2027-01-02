fn held_key<'a>(s: &mut UiSession<Recorder>, name: impl Into<TestKey<'a>>, pressed: bool, modifiers: Modifiers) -> InputReply {
    let TestKey(name, latin) = name.into();
    s.input(UiInput::Key {
        key: name.into(),
        latin: latin.map(str::to_owned),
        pressed,
        repeat: false,
        modifiers,
        editing: false,
        divider: None,
    })
    .unwrap()
}

fn alt() -> Modifiers {
    Modifiers { alt: true, ..Modifiers::default() }
}

fn sampling(s: &UiSession<Recorder>) -> bool {
    s.layer_interaction.tool.picks_color()
}

#[test]
fn layout_shortcuts_release_the_latin_hold_key() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    let mut holds = s.state.settings.hold_keys(Platform::Gtk);
    holds.iter_mut().find(|hold| hold.key.key == "alt").unwrap().key = KeyChord::new("b", Modifiers::default());
    s.state.settings.hold_keys = Some(holds);
    assert!(held_key(&mut s, ("и", "b"), true, Modifiers::default()).handled);
    assert!(sampling(&s));
    held_key(&mut s, ("и", "b"), false, Modifiers::default());
    assert!(painting_with(&s, preset));
    assert!(s.interaction.holds.is_empty() && s.interaction.pressed.is_empty() && s.interaction.keys.is_empty());
}

fn painting_with(s: &UiSession<Recorder>, preset: u32) -> bool {
    s.layer_interaction.tool == LayerCanvasTool::Paint && s.state.brush.preset == preset
}

#[test]
fn alt_samples_color_while_held_and_restores_the_brush() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    let reply = held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(reply.handled && reply.change.regions & regions::BRUSH != 0);
    assert!(sampling(&s));
    assert!(s.eyedropper.picking.previous.is_some());
    let reply = held_key(&mut s, "Alt_L", false, alt());
    assert!(reply.handled);
    assert!(painting_with(&s, preset));
    assert!(s.eyedropper.picking.previous.is_none());
    assert!(s.interaction.holds.is_empty() && s.interaction.hold_base.is_none());
}

#[test]
fn space_and_alt_choose_zoom_out_in_every_press_and_release_order() {
    for press_space_first in [true, false] {
        for release_space_first in [true, false] {
            let mut s = session(Platform::Gtk);
            let preset = s.state.brush.preset;
            if press_space_first {
                held_key(&mut s, " ", true, Modifiers::default());
                held_key(&mut s, "Alt_L", true, Modifiers::default());
            } else {
                held_key(&mut s, "Alt_L", true, Modifiers::default());
                assert!(held_key(&mut s, " ", true, alt()).handled);
            }
            assert_eq!(s.interaction.navigation.as_ref().map(|(_, mode)| *mode), Some(NavigationMode::ZoomOut));
            assert!(!sampling(&s));
            if release_space_first {
                assert!(!held_key(&mut s, " ", false, alt()).pan_cursor);
                assert!(sampling(&s));
                held_key(&mut s, "Alt_L", false, alt());
            } else {
                assert!(held_key(&mut s, "Alt_L", false, alt()).pan_cursor);
                assert!(painting_with(&s, preset));
                held_key(&mut s, " ", false, Modifiers::default());
            }
            assert!(s.interaction.navigation.is_none());
            assert!(painting_with(&s, preset), "{press_space_first} {release_space_first}");
        }
    }
}

#[test]
fn apple_space_then_command_chooses_zoom_without_the_spotlight_chord() {
    let mode = |s: &UiSession<Recorder>| s.interaction.navigation.as_ref().map(|(_, mode)| *mode);
    for platform in [Platform::Mac, Platform::Ios] {
        let mut s = session(platform);
        held_key(&mut s, " ", true, Modifiers::default());
        assert_eq!(mode(&s), Some(NavigationMode::Pan), "{platform:?}");
        held_key(&mut s, "Meta", true, Modifiers { command: true, ..Modifiers::default() });
        assert_eq!(mode(&s), Some(NavigationMode::Zoom), "{platform:?}");
        held_key(&mut s, "Meta", false, Modifiers::default());
        assert_eq!(mode(&s), Some(NavigationMode::Pan), "{platform:?}");
        held_key(&mut s, " ", false, Modifiers::default());
        assert!(s.interaction.navigation.is_none());
        held_key(&mut s, "Alt_L", true, alt());
        held_key(&mut s, " ", true, alt());
        assert_eq!(mode(&s), Some(NavigationMode::ZoomOut), "{platform:?}");
        held_key(&mut s, " ", false, alt());
        held_key(&mut s, "Alt_L", false, Modifiers::default());
        assert!(s.interaction.navigation.is_none());
    }
}

#[test]
fn only_the_keyboards_primary_modifier_key_reads_as_command() {
    for (platform, primary, other) in [(Platform::Gtk, "Control_L", "Super_L"), (Platform::Mac, "Super_L", "Control_L"), (Platform::Ios, "Super_L", "Control_L")] {
        let mut s = session(platform);
        held_key(&mut s, other, true, Modifiers::default());
        assert!(!s.interaction.modifiers.command, "{platform:?} {other}");
        held_key(&mut s, other, false, Modifiers::default());
        held_key(&mut s, primary, true, Modifiers::default());
        assert!(s.interaction.modifiers.command, "{platform:?} {primary}");
        held_key(&mut s, primary, false, Modifiers { command: true, ..Modifiers::default() });
        assert!(!s.interaction.modifiers.command, "{platform:?} {primary}");
    }
}

#[test]
fn tool_keys_switch_on_tap_and_return_after_a_held_use() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    held_key(&mut s, "e", true, Modifiers::default());
    held_key(&mut s, "e", false, Modifiers::default());
    assert_eq!(s.state.brush.tool, Tool::Eraser, "a tap switches tools");
    invoke(&mut s, CommandId::Brush);
    s.dispatch(UiAction::SelectBrush { id: preset }).unwrap();
    held_key(&mut s, "e", true, Modifiers::default());
    assert_eq!(s.state.brush.tool, Tool::Eraser);
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Up, 1.));
    held_key(&mut s, "e", false, Modifiers::default());
    s.frame(3, 3).unwrap();
    assert!(painting_with(&s, preset), "holding the key and drawing returns on release");
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    held_key(&mut s, "e", true, alt());
    assert_eq!(s.state.brush.tool, Tool::Eraser, "a tool key chosen during a hold replaces it");
    held_key(&mut s, "e", false, alt());
    held_key(&mut s, "Alt_L", false, alt());
    assert_eq!(s.state.brush.tool, Tool::Eraser);
}

#[test]
fn held_modifiers_do_not_block_other_chords() {
    let mut s = session(Platform::Gtk);
    let size = s.state.brush.diameter;
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    held_key(&mut s, "Shift_L", true, alt());
    assert!(sampling(&s));
    held_key(&mut s, "Shift_L", false, Modifiers { shift: true, alt: true, ..Modifiers::default() });
    held_key(&mut s, "Alt_L", false, alt());
    held_key(&mut s, "]", true, Modifiers::default());
    assert!(s.state.brush.diameter > size);
    let increased = s.state.brush.diameter;
    held_key(&mut s, "]", false, Modifiers::default());
    held_key(&mut s, "Control_L", true, Modifiers::default());
    held_key(&mut s, "z", true, Modifiers { command: true, ..Modifiers::default() });
    assert_eq!(s.state.brush.diameter, increased, "brush size is not document history");
}

#[test]
fn selection_tools_keep_alt_for_their_own_modes() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Lasso);
    let tool = s.layer_interaction.tool;
    assert!(tool.selection_tool().is_some());
    let reply = held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(!reply.handled);
    assert_eq!(s.layer_interaction.tool, tool);
    assert!(s.interaction.modifiers.alt && s.interaction.holds.is_empty());
    held_key(&mut s, "Alt_L", false, alt());
    assert!(!s.interaction.modifiers.alt);
}

#[test]
fn blur_ends_holds_idempotently() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(sampling(&s));
    s.input(UiInput::Blur).unwrap();
    assert!(painting_with(&s, preset));
    assert!(s.interaction.holds.is_empty() && s.interaction.held_tool.is_none());
    s.input(UiInput::Blur).unwrap();
    assert!(painting_with(&s, preset));
    assert!(!held_key(&mut s, "Alt_L", false, Modifiers::default()).handled);
    assert!(painting_with(&s, preset));
}

#[test]
fn holds_wait_for_an_active_stroke_to_finish() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(painting_with(&s, preset), "a stroke keeps its tool");
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert!(sampling(&s), "the pending hold applies once idle");
    s.pen(event(&s, 5, PenPhase::Down, 1.));
    held_key(&mut s, "Alt_L", false, alt());
    s.pen(event(&s, 6, PenPhase::Up, 1.));
    s.frame(7, 7).unwrap();
    picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
    s.frame(11, 11).unwrap();
    assert!(painting_with(&s, preset));
}

#[test]
fn releasing_keys_restores_every_keyboard_hold_and_rearms_suppressed_keys() {
    for target in ["command.Eyedropper", "brush.3", "command.Hand", "command.Zoom", "command.ZoomOut", "command.RotateView", "color.transparent", "command.SnapRulers"] {
        let mut s = session(Platform::Windows);
        let baseline = (s.layer_interaction.tool, s.state.brush.preset, s.state.colors.slot, s.command(CommandId::SnapRulers).selected);
        let mut holds = s.state.settings.hold_keys(Platform::Windows);
        for action in holds.iter_mut().find(|hold| hold.key.key == "alt").unwrap().actions.values_mut() { *action = target.into(); }
        s.state.settings.hold_keys = Some(holds);
        held_key(&mut s, "Alt_L", true, Modifiers::default());
        assert!(!s.interaction.modifier_holds.is_empty(), "{target}");
        for _ in 0..2 {
            assert!(!s.input(UiInput::ReleaseKeys).unwrap().cancel_paint);
            assert_eq!((s.layer_interaction.tool, s.state.brush.preset, s.state.colors.slot, s.command(CommandId::SnapRulers).selected), baseline, "{target}");
            assert!(s.interaction.keys.is_empty() && s.interaction.pressed.is_empty() && s.interaction.modifier_holds.is_empty());
            assert!(s.interaction.holds.is_empty() && s.interaction.momentary.is_empty() && s.interaction.suppressed.is_empty());
            assert!(s.interaction.navigation.is_none() && !s.interaction.navigation_tap && s.interaction.modifiers == Modifiers::default());
        }
    }
    let mut s = session(Platform::Windows);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    invoke(&mut s, CommandId::Move);
    assert!(!s.interaction.suppressed.is_empty());
    s.workspace_transition = true;
    s.input(UiInput::ReleaseKeys).unwrap();
    s.workspace_transition = false;
    assert!(s.interaction.suppressed.is_empty() && s.interaction.keys.is_empty());
    invoke(&mut s, CommandId::Pen);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(sampling(&s));
}

#[test]
fn releasing_keys_preserves_contacts_and_settles_used_springs_after_the_stroke() {
    for key in ["e", "t"] {
        let mut s = session(Platform::Windows);
        s.state.settings.shortcuts.insert("color.transparent".into(), vec![KeyChord::new("t", Modifiers::default())]);
        let preset = s.state.brush.preset;
        held_key(&mut s, key, true, Modifiers::default());
        s.pen(event(&s, 1, PenPhase::Down, 1.));
        s.pen(event(&s, 2, PenPhase::Move, 1.));
        assert!(!s.input(UiInput::ReleaseKeys).unwrap().cancel_paint);
        assert!(s.interaction.spring.is_none() && !s.interaction.restores.is_empty());
        s.pen(event(&s, 3, PenPhase::Up, 1.));
        s.frame(4, 4).unwrap();
        assert!(painting_with(&s, preset) && !s.state.colors.transparent());
        assert!(s.interaction.restores.is_empty());
        held_key(&mut s, key, true, Modifiers::default());
        s.input(UiInput::ReleaseKeys).unwrap();
        assert!(s.interaction.spring.is_none());
        assert!(if key == "e" { s.state.brush.tool == Tool::Eraser } else { s.state.colors.transparent() });
    }
    for key in [" ", "r", "z"] {
        let mut s = session(Platform::Windows);
        let preset = s.state.brush.preset;
        held_key(&mut s, key, true, Modifiers::default());
        assert!(s.interaction.navigation.is_some());
        s.input(UiInput::ReleaseKeys).unwrap();
        assert!(s.interaction.navigation.is_none() && painting_with(&s, preset));
    }
    let mut s = session(Platform::Windows);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(!picker_pointer(&mut s, 9, ContactPhase::Down, PointerKind::Pen, [100., 100.]).paint);
    s.input(UiInput::ReleaseKeys).unwrap();
    assert!(!picker_pointer(&mut s, 9, ContactPhase::Up, PointerKind::Pen, [110., 100.]).paint);
    s.frame(5, 5).unwrap();
    picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
    s.frame(11, 11).unwrap();
    assert!(!sampling(&s) && !s.engine.can_undo());
}

#[test]
fn releasing_keys_defers_momentary_restoration_until_an_operation_ends() {
    let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, snapping_document(), [1600, 1000], Platform::Windows).unwrap();
    s.frame(1, 1).unwrap();
    let mut holds = s.state.settings.hold_keys(Platform::Windows);
    for action in holds.iter_mut().find(|hold| hold.key.key == "alt").unwrap().actions.values_mut() { *action = "color.transparent".into(); }
    s.state.settings.hold_keys = Some(holds);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(s.state.colors.transparent());
    s.begin_transform().unwrap();
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 100., 80.]); }
    assert!(s.operation.transforming());
    s.input(UiInput::ReleaseKeys).unwrap();
    assert!(s.interaction.momentary.is_empty() && !s.interaction.restores.is_empty());
    assert!(s.state.colors.transparent());
    s.cancel_transform().unwrap();
    s.frame(2, 2).unwrap();
    assert!(!s.state.colors.transparent() && s.interaction.restores.is_empty());
}

#[test]
fn releasing_keys_preserves_pen_button_holds_and_navigation() {
    for target in ["brush.3", "command.Hand", "color.transparent"] {
        let mut s = session(Platform::Windows);
        bind(&mut s, "pen.button.primary", target);
        s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
        let held = (s.state.brush.preset, s.state.colors.slot, s.interaction.navigation.clone());
        s.input(UiInput::ReleaseKeys).unwrap();
        assert_eq!((s.state.brush.preset, s.state.colors.slot, s.interaction.navigation.clone()), held);
        s.input(UiInput::Blur).unwrap();
        assert!(s.interaction.holds.is_empty() && s.interaction.momentary.is_empty() && s.interaction.navigation.is_none());
    }
}

#[test]
fn explicit_tool_choice_ends_the_hold() {
    let mut s = session(Platform::Gtk);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(sampling(&s));
    invoke(&mut s, CommandId::Move);
    let tool = s.layer_interaction.tool;
    assert!(s.interaction.holds.is_empty() && s.interaction.hold_base.is_none());
    assert!(!held_key(&mut s, "Alt_L", false, alt()).handled);
    assert_eq!(s.layer_interaction.tool, tool);
}

#[test]
fn sampling_rearms_while_the_hold_continues() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    assert!(s.cancel_picker());
    held_key(&mut s, "Shift_L", true, alt());
    assert!(s.eyedropper.picking.previous.is_some());
    held_key(&mut s, "Shift_L", false, alt());
    held_key(&mut s, "Alt_L", false, alt());
    assert!(painting_with(&s, preset));
}

#[test]
fn relative_steps_follow_the_tool_setting_bounds() {
    let mut s = session(Platform::Gtk);
    let step = |s: &mut UiSession<Recorder>, key: &str, repeat: bool| {
        s.input(UiInput::Key {
            latin: None,
            key: key.into(),
            pressed: true,
            repeat,
            modifiers: Modifiers::default(),
            editing: false,
            divider: None,
        })
        .unwrap()
    };
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 13. }).unwrap();
    let mut sizes = Vec::new();
    for (key, presses) in [("]", 3), ("[", 4)] {
        for press in 0..presses {
            step(&mut s, key, press > 0);
            sizes.push(s.state.brush.diameter);
        }
        held_key(&mut s, key, false, Modifiers::default());
    }
    assert_eq!(sizes, [15., 17., 20., 17., 15., 12., 10.], "size keys step through the brush size presets");
    let setting = s.state.tool_settings.iter().find(|c| c.id == "size").unwrap().clone();
    for (key, steps, bound) in [("[", BRUSH_SIZES.len(), setting.numeric.min), ("]", 2 * BRUSH_SIZES.len(), setting.numeric.max)] {
        for _ in 0..steps { step(&mut s, key, true); }
        assert_eq!(s.state.brush.diameter, bound as f32);
        held_key(&mut s, key, false, Modifiers::default());
    }
    invoke(&mut s, CommandId::Hand);
    let before = s.state.brush.clone();
    assert!(step(&mut s, "[", false).handled);
    assert_eq!(s.state.brush, before);
}

#[test]
fn scoped_bindings_conflict_whenever_their_tools_overlap() {
    let platform = Platform::Gtk;
    let mut settings = Settings::default();
    let bracket = KeyChord::new("[", Modifiers::default());
    let matched = |settings: &Settings, chord: &KeyChord, canvas| {
        settings.shortcut_match(chord, platform, canvas).map(|d| d.id)
    };
    settings.shortcuts.insert(CommandId::Undo.shortcut_id(), vec![bracket.clone()]);
    assert_eq!(
        matched(&settings, &bracket, Some(ToolCategory::Drawing)),
        Some(CommandId::Undo.shortcut_id()),
        "an explicit saved binding keeps a newer default from shadowing it"
    );
    settings.shortcuts.insert("tool_setting.size.decrease".into(), vec![bracket.clone()]);
    assert_eq!(matched(&settings, &bracket, Some(ToolCategory::Drawing)).as_deref(), Some("tool_setting.size.decrease"));
    assert_eq!(matched(&settings, &bracket, None), Some(CommandId::Undo.shortcut_id()));
    assert_eq!(
        settings.conflicts(&CommandId::Undo.shortcut_id(), &bracket, platform).into_iter().next().map(|d| d.id).as_deref(),
        Some("tool_setting.size.decrease"),
        "a key that does two things with the same tool is a conflict"
    );
    settings.validate_shortcuts().expect("overlaps saved by earlier versions still load");
    let alt = KeyChord::new("alt_l", Modifiers::default());
    assert_eq!(alt.key, "alt");
    assert_eq!(matched(&settings, &alt, Some(ToolCategory::Drawing)), None, "modifier keys aren't press shortcuts");
    let table = settings.hold_keys(platform);
    let alt_key = table.iter().find(|h| h.key == alt).unwrap();
    assert_eq!(alt_key.actions.get(&ToolCategory::Drawing).map(String::as_str), Some("command.Eyedropper"));
    assert!(!alt_key.actions.contains_key(&ToolCategory::Selection));
    assert_eq!(
        settings.conflicts(&CommandId::Undo.shortcut_id(), &alt, platform).into_iter().next().map(|d| d.id),
        Some("modifier:Alt".to_string()),
        "a modifier key conflicts with shortcuts on the same key"
    );
    settings.shortcuts.insert(CommandId::Undo.shortcut_id(), vec![alt]);
    assert!(settings.validate_shortcuts().is_err(), "instant actions need a non-modifier key");
}

#[test]
fn settings_json_defaults_include_pan_and_modifier_bindings() {
    let settings: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(settings.keys("hold.eyedropper"), vec![KeyChord::new("alt", Modifiers::default())]);
    assert_eq!(
        settings.keys("canvas.pan"),
        vec![KeyChord::new(" ", Modifiers::default()), KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers::default())]
    );
}

#[test]
fn modifier_keys_record_bare_modifiers_and_combinations() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    preference(&mut s, PreferenceAction::AddModifierKey);
    held_key(&mut s, "Shift_L", true, Modifiers::default());
    let capture = s.preferences().unwrap().capture.unwrap();
    assert_eq!((capture.chord.clone(), capture.shortcut.as_str()), (Some(KeyChord::new("shift", Modifiers::default())), "Shift"));
    held_key(&mut s, " ", true, Modifiers { shift: true, ..Modifiers::default() });
    let capture = s.preferences().unwrap().capture.unwrap();
    assert_eq!(capture.shortcut, "Shift+Space", "the fullest combination held is kept");
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false, shown: None });
    let editor = s.preferences().unwrap().modifier_editor.unwrap();
    assert_eq!(editor.label, "Shift+Space");
    assert_eq!(editor.actions.len(), 1, "one action for every tool until asked otherwise");
    for (key, allowed) in [("q", true), ("F13", true), ("pad_button_3", true), ("gamepad_a", true), ("XF86Tools", true)] {
        preference(&mut s, PreferenceAction::AddModifierKey);
        held_key(&mut s, key, true, Modifiers::default());
        let capture = s.preferences().unwrap().capture.unwrap();
        assert_eq!(capture.error.is_none(), allowed, "{key}: {capture:?}");
        held_key(&mut s, key, false, Modifiers::default());
        preference(&mut s, PreferenceAction::CancelShortcut);
    }
    preference(&mut s, PreferenceAction::AddModifierKey);
    held_key(&mut s, "Escape", true, Modifiers::default());
    assert!(s.preferences().unwrap().capture.is_none(), "Escape cancels instead");
    held_key(&mut s, "Escape", false, Modifiers::default());
    preference(&mut s, PreferenceAction::AddModifierKey);
    held_key(&mut s, "Alt_L", true, Modifiers::default());
    let capture = s.preferences().unwrap().capture.unwrap();
    assert!(capture.existing && capture.notice == "Already a modifier key" && capture.conflict.is_none());
    held_key(&mut s, "Alt_L", false, alt());
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false, shown: None });
    assert_eq!(s.preferences().unwrap().modifier_editor.unwrap().label, "Alt", "confirming opens the existing key");
    preference(&mut s, PreferenceAction::AddModifierKey);
    held_key(&mut s, "e", true, Modifiers::default());
    assert_eq!(s.preferences().unwrap().capture.unwrap().conflict.as_deref(), Some("Eraser"), "keys used by shortcuts conflict");
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    held_key(&mut s, "e", false, Modifiers::default());
    assert!(s.state.settings.keys(&CommandId::Eraser.shortcut_id()).is_empty(), "reassigning takes the key from the shortcut");
    assert_eq!(s.preferences().unwrap().modifier_editor.unwrap().label, "E");
}

#[test]
fn catalog_lists_held_and_step_bindings() {
    let mut s = session(Platform::Gtk);
    let catalog = s.command_catalog();
    let held = catalog.iter().find(|d| d.id == "hold.eyedropper").unwrap();
    assert_eq!(held.shortcut, "Alt");
    let step = catalog.iter().find(|d| d.id == "tool_setting.size.increase").unwrap();
    assert_eq!(step.shortcut, "]");
    assert!(step.enabled);
    invoke(&mut s, CommandId::Hand);
    let step = s.command_catalog().into_iter().find(|d| d.id == "tool_setting.size.increase").unwrap();
    assert!(!step.enabled);
    assert_eq!(step.disabled_reason.as_deref(), Some("The selected tool has no size setting"));
}

#[test]
fn brush_hardness_and_opacity_keys_step_set_and_ignore_unsupported_tools() {
    let shift = Modifiers { shift: true, ..Modifiers::default() };
    let ctrl = Modifiers { command: true, ..Modifiers::default() };
    let tap = |s: &mut UiSession<Recorder>, k: &str, modifiers: Modifiers| {
        let reply = held_key(s, k, true, modifiers);
        held_key(s, k, false, modifiers);
        reply
    };

    let setting = |s: &UiSession<Recorder>, id: &str| {
        s.state.tool_settings.iter().find(|f| f.id == id).unwrap().value
    };

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Monoline as u32 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.5 }).unwrap();
    for (k, expected) in [("[", 0.4), ("{", 0.3), ("]", 0.4), ("}", 0.5)] {
        assert!(tap(&mut s, k, shift).handled, "{k}");
        let value = setting(&s, "hardness");
        assert!((value - expected).abs() < 1e-4, "{k}: got {value}, want {expected}");
    }

    invoke(&mut s, CommandId::SelectionBrush);
    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.6 }).unwrap();
    tap(&mut s, "[", shift);
    assert!((setting(&s, "selection_brush_hardness") - 0.5).abs() < 1e-4);
    tap(&mut s, "}", shift);
    assert!((setting(&s, "selection_brush_hardness") - 0.6).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    let before = s.state.brush.clone();
    assert!(tap(&mut s, "[", shift).handled);
    assert!(s.state.notice.is_none() && s.state.brush == before);

    let mut csp = session(Platform::Gtk);
    let mut settings = csp.state.settings.clone();
    crate::keymaps::select(&mut settings, "clip-studio").unwrap();
    csp.apply_settings(settings).unwrap();
    csp.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Monoline as u32 }).unwrap();
    csp.dispatch(UiAction::SetBrushOpacity { value: 0.5 }).unwrap();
    tap(&mut csp, "[", ctrl);
    assert!((csp.state.brush.opacity - 0.4).abs() < 1e-4);
    tap(&mut csp, "]", ctrl);
    assert!((csp.state.brush.opacity - 0.5).abs() < 1e-4);
    csp.dispatch(UiAction::StepToolSetting { id: "opacity".into(), steps: 1. }).unwrap();
    assert!((csp.state.brush.opacity - 0.51).abs() < 1e-4);

    for preset_id in ["photoshop", "affinity"] {
        let mut p = session(Platform::Gtk);
        let mut settings = p.state.settings.clone();
        crate::keymaps::select(&mut settings, preset_id).unwrap();
        p.apply_settings(settings).unwrap();
        p.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Monoline as u32 }).unwrap();
        invoke(&mut p, CommandId::RotateRight);
        let rotation = p.state.camera.rotation;
        for (digit, expected) in [("1", 0.1), ("5", 0.5), ("9", 0.9), ("0", 1.0)] {
            assert!(tap(&mut p, digit, Modifiers::default()).handled, "{preset_id} {digit}");
            assert!((p.state.brush.opacity - expected).abs() < 1e-4, "{preset_id} {digit}");
        }
        assert_eq!(p.state.camera.rotation, rotation, "{preset_id} 5 does not reset rotation");
        invoke(&mut p, CommandId::Gradient);
        assert!(tap(&mut p, "6", Modifiers::default()).handled);
        assert!((setting(&p, "opacity") - 0.6).abs() < 1e-4, "{preset_id} gradient opacity");
        p.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::LiquifyPush as u32 }).unwrap();
        let before = p.state.brush.clone();
        assert!(tap(&mut p, "3", Modifiers::default()).handled);
        assert!(p.state.notice.is_none() && p.state.brush == before);
        invoke(&mut p, CommandId::Hand);
        assert!(tap(&mut p, "4", Modifiers::default()).handled);
        assert!(p.state.notice.is_none());
    }
}

#[test]
fn right_mouse_button_runs_modifier_actions_and_falls_back_to_pan() {
    let mouse = |s: &mut UiSession<Recorder>, phase, button, position| {
        s.input(UiInput::Pointer { id: 1, phase, kind: PointerKind::Mouse, button, position, time_ns: 0 }).unwrap()
    };
    let select_keymap = |s: &mut UiSession<Recorder>, id: &str| {
        let mut settings = s.state.settings.clone();
        crate::keymaps::select(&mut settings, id).unwrap();
        s.apply_settings(settings).unwrap();
    };
    let right_key = KeyChord::new(crate::RIGHT_MOUSE_BUTTON, Modifiers::default());
    assert!(right_key.holdable());
    assert!(right_key.validate_for(true).is_ok());
    assert!(right_key.validate().is_err());

    for platform in Platform::ALL {
        let mut s = session(platform);
        assert_eq!(right_key.label(platform), "Right button");
        let before = s.state.camera.translation;
        mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [300., 300.]);
        mouse(&mut s, ContactPhase::Move, PointerButton::Secondary, [360., 320.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [360., 320.]);
        assert_ne!(s.state.camera.translation, before, "{platform:?}: default right drag pans");

        let mut legacy = s.state.settings.clone();
        legacy.hold_keys = Some(vec![crate::HoldKey {
            key: KeyChord::new("alt", Modifiers::default()),
            actions: [(ToolCategory::Drawing, CommandId::Eyedropper.shortcut_id())].into_iter().collect(),
        }]);
        s.apply_settings(legacy).unwrap();
        let before = s.state.camera.translation;
        mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [300., 300.]);
        mouse(&mut s, ContactPhase::Move, PointerButton::Secondary, [350., 300.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [350., 300.]);
        assert_ne!(s.state.camera.translation, before, "{platform:?}: saved hold table without right button still pans");

        let mut s = session(platform);
        select_keymap(&mut s, "clip-studio");
        let preset = s.state.brush.preset;
        assert!(mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [200., 200.]).handled);
        assert!(sampling(&s), "{platform:?}: Clip Studio right-click samples color");
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [200., 200.]);
        s.frame(1, 1).unwrap();
        let req = s.engine.backend().sample_requests.last().unwrap().request_id;
        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample { request_id: req, rgba: [0.2, 0.7, 0.3, 1.0], layer: None });
        s.frame(2, 2).unwrap();
        assert!(painting_with(&s, preset), "{platform:?}: releasing returns to the brush");
        let before = s.state.camera.translation;
        mouse(&mut s, ContactPhase::Down, PointerButton::Pan, [300., 300.]);
        mouse(&mut s, ContactPhase::Move, PointerButton::Pan, [350., 300.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Pan, [350., 300.]);
        assert_ne!(s.state.camera.translation, before, "{platform:?}: middle button always pans");
        invoke(&mut s, CommandId::Hand);
        mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [200., 200.]);
        assert!(sampling(&s), "{platform:?}: Clip Studio right-click samples from Hand tool too");
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [200., 200.]);
        s.frame(3, 3).unwrap();
        let req = s.engine.backend().sample_requests.last().unwrap().request_id;
        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample { request_id: req, rgba: [0.8, 0.1, 0.2, 1.0], layer: None });
        s.frame(4, 4).unwrap();
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Hand);

        let mut s = session(platform);
        select_keymap(&mut s, "photoshop");
        let size_before = s.state.brush.diameter;
        held_key(&mut s, "Alt_L", true, Modifiers::default());
        assert!(sampling(&s));
        mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [300., 300.]);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::BrushSize), "{platform:?}: Photoshop Alt+right button resizes brush");
        mouse(&mut s, ContactPhase::Move, PointerButton::Secondary, [420., 300.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [420., 300.]);
        assert!(s.state.brush.diameter > size_before, "{platform:?}: Photoshop Alt+right drag changes size");
        held_key(&mut s, "Alt_L", false, alt());
        assert!(painting_with(&s, s.state.brush.preset));

        let mut s = session(platform);
        select_keymap(&mut s, "krita");
        let size_before = s.state.brush.diameter;
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), Some(NavigationMode::BrushDiameter), "{platform:?}: Krita Shift resizes brush");
        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [300., 300.]);
        mouse(&mut s, ContactPhase::Move, PointerButton::Primary, [420., 300.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [420., 300.]);
        assert!(s.state.brush.diameter > size_before);
        let rot_before = s.state.camera.rotation;
        held_key(&mut s, " ", true, Modifiers { shift: true, ..Modifiers::default() });
        assert_eq!(s.navigation_mode(), Some(NavigationMode::Rotate), "{platform:?}: Shift+Space still rotates in Krita");
        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [400., 300.]);
        mouse(&mut s, ContactPhase::Move, PointerButton::Primary, [400., 400.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [400., 400.]);
        assert_ne!(s.state.camera.rotation, rot_before);
        held_key(&mut s, " ", false, Modifiers { shift: true, ..Modifiers::default() });
        held_key(&mut s, "Shift_L", false, Modifiers::default());
        invoke(&mut s, CommandId::SelectionBrush);
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), None, "{platform:?}: Selection Brush keeps Shift for adding in Krita");
        held_key(&mut s, "Shift_L", false, Modifiers::default());
    }

    let mut s = session(Platform::Gtk);
    type Check = fn(&mut UiSession<Recorder>, &InputReply);
    let cases: [(&str, Check); 5] = [
        ("command.Zoom", |s, _| assert_eq!(s.navigation_mode(), Some(NavigationMode::Zoom))),
        ("command.RotateView", |s, _| assert_eq!(s.navigation_mode(), Some(NavigationMode::Rotate))),
        ("command.Eraser", |s, reply| assert!(reply.paint && s.is_erasing())),
        ("color.transparent", |s, reply| assert!(reply.paint && s.state.colors.slot == ColorSlot::Transparent)),
        ("command.FlipHorizontal", |s, reply| assert!(!reply.paint && s.state.camera.flipped[0])),
    ];
    for (target, check) in cases {
        let mut settings = s.state.settings.clone();
        settings.hold_keys = Some(vec![crate::HoldKey {
            key: right_key.clone(),
            actions: [(ToolCategory::Drawing, target.into())].into_iter().collect(),
        }]);
        s.apply_settings(settings).unwrap();
        let down = mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [300., 300.]);
        check(&mut s, &down);
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [300., 300.]);
        assert_eq!(s.navigation_mode(), None, "{target}");
        assert!(!s.is_erasing(), "{target}");
        assert_eq!(s.state.colors.slot, ColorSlot::Foreground, "{target}");
        assert!(!s.state.camera.flipped[0], "{target}");
    }
}

#[test]
fn select_layer_from_canvas_uses_one_request_expands_folders_and_follows_keymaps() {
    let mouse = |s: &mut UiSession<Recorder>, phase, button, position| {
        s.input(pointer_input(1, phase, PointerKind::Mouse, button, position, 1_000_000_000)).unwrap()
    };
    let select_keymap = |s: &mut UiSession<Recorder>, id: &str| {
        let mut settings = s.state.settings.clone();
        crate::keymaps::select(&mut settings, id).unwrap();
        s.apply_settings(settings).unwrap();
    };
    for platform in Platform::ALL {
        let mut s = session(platform);
        let primary = if platform.apple() { "Meta_L" } else { "Control_L" };
        let bottom = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let group = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::AddLayer);
        let nested = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer {
            action: LayerAction::Reparent { id: occurrence_token(nested), parent: Some(occurrence_token(group)), index: 0 },
        }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(nested), value: true } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Collapse { id: occurrence_token(group) } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(bottom), mask: false } }).unwrap();
        assert!(s.layer_interaction.collapsed.contains(&group));

        let checkpoint = s.engine.checkpoint();
        let camera = s.state.camera.clone();
        let cmd_shift = Modifiers { command: true, shift: true, alt: false };
        held_key(&mut s, primary, true, Modifiers { command: true, ..Modifiers::default() });
        held_key(&mut s, "Shift_L", true, cmd_shift);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?}");
        assert_eq!(s.canvas_system_cursor(), crate::CanvasSystemCursor::Crosshair);

        let down = mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [500., 500.]);
        assert!(down.handled && !down.paint);
        let up = mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [500., 500.]);
        assert!(up.handled && up.change.canvas_wake);
        assert!(s.eyedropper.busy());
        s.frame(1, 1).unwrap();
        assert_eq!(s.engine.backend().sample_requests.len(), 1, "{platform:?}: one request per click");
        let req = s.engine.backend().sample_requests[0];
        assert_eq!(req.source, layer_render::ColorSampleSource::TopLayer);
        assert_eq!(req.area, layer_render::ColorSampleArea::Point);
        assert_eq!(req.position, [500, 500]);

        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample {
            request_id: req.request_id.wrapping_add(99),
            rgba: [0.; 4],
            layer: Some(nested),
        });
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().working.occurrence, Some(bottom), "{platform:?}: stale reply ignored");

        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [500., 500.]);
        mouse(&mut s, ContactPhase::Cancel, PointerButton::Primary, [500., 500.]);
        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [-50., -50.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [-50., -50.]);
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.backend().sample_requests.len(), 1, "{platform:?}: cancel and outside clicks send nothing");

        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [500., 500.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [500., 500.]);
        s.frame(4, 4).unwrap();
        let req2 = *s.engine.backend().sample_requests.last().unwrap();
        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample {
            request_id: req2.request_id,
            rgba: [0.; 4],
            layer: None,
        });
        s.frame(5, 5).unwrap();
        assert_eq!(s.engine.document().working.occurrence, Some(bottom), "{platform:?}: empty pick keeps active layer");

        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [500., 500.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [500., 500.]);
        s.frame(6, 6).unwrap();
        let req3 = *s.engine.backend().sample_requests.last().unwrap();
        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample {
            request_id: req3.request_id,
            rgba: [0.; 4],
            layer: Some(nested),
        });
        s.frame(7, 7).unwrap();
        assert_eq!(s.engine.document().working.occurrence, Some(nested), "{platform:?}: selects locked nested layer");
        assert!(!s.layer_interaction.collapsed.contains(&group), "{platform:?}: expands collapsed ancestor");
        assert_eq!(s.state.layer_tools.editing_layer.as_ref().map(|l| l.id), Some(occurrence_token(nested)));
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.state.camera.view(), camera.view());
        assert_eq!(s.engine.backend().dabs, 0);

        held_key(&mut s, "Shift_L", false, Modifiers { command: true, ..Modifiers::default() });
        held_key(&mut s, primary, false, Modifiers::default());
        invoke(&mut s, CommandId::Undo);
        let undone = s.engine.checkpoint();
        held_key(&mut s, primary, true, Modifiers { command: true, ..Modifiers::default() });
        held_key(&mut s, "Shift_L", true, cmd_shift);
        assert!(held_key(&mut s, "z", true, cmd_shift).handled, "{platform:?}: Ctrl+Shift+Z still redoes");
        assert_ne!(s.engine.checkpoint(), undone);
        held_key(&mut s, "z", false, cmd_shift);
        held_key(&mut s, "Shift_L", false, Modifiers { command: true, ..Modifiers::default() });
        held_key(&mut s, primary, false, Modifiers::default());

        let mut settings = s.state.settings.clone();
        settings.hold_keys = Some(vec![
            crate::HoldKey {
                key: KeyChord { key: crate::shortcuts::RIGHT_MOUSE_BUTTON.into(), command: false, shift: false, alt: false },
                actions: [(ToolCategory::Drawing, crate::shortcuts::PICK_LAYER.into())].into_iter().collect(),
            },
            crate::HoldKey {
                key: KeyChord { key: "control".into(), command: false, shift: false, alt: false },
                actions: [(ToolCategory::Drawing, crate::shortcuts::PICK_LAYER.into())].into_iter().collect(),
            },
        ]);
        s.apply_settings(settings).unwrap();
        let before_reqs = s.engine.backend().sample_requests.len();
        mouse(&mut s, ContactPhase::Down, PointerButton::Secondary, [500., 500.]);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer));
        mouse(&mut s, ContactPhase::Up, PointerButton::Secondary, [500., 500.]);
        s.frame(8, 8).unwrap();
        assert_eq!(s.engine.backend().sample_requests.len(), before_reqs + 1, "{platform:?}: right-button bound to Select layer");
        let req4 = *s.engine.backend().sample_requests.last().unwrap();
        s.engine.backend_mut().sample_reply = Some(layer_render::ColorSample {
            request_id: req4.request_id,
            rgba: [0.; 4],
            layer: None,
        });
        s.frame(9, 9).unwrap();

        let before_reqs = s.engine.backend().sample_requests.len();
        held_key(&mut s, "Control_L", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?}: custom bare Ctrl works with brush");
        mouse(&mut s, ContactPhase::Down, PointerButton::Primary, [500., 500.]);
        mouse(&mut s, ContactPhase::Up, PointerButton::Primary, [500., 500.]);
        held_key(&mut s, "Control_L", false, Modifiers::default());
        s.frame(10, 10).unwrap();
        assert_eq!(s.engine.backend().sample_requests.len(), before_reqs + 1, "{platform:?}: custom bare Ctrl sends pick request");

        for preset in ["photoshop", "affinity"] {
            let mut s = session(platform);
            select_keymap(&mut s, preset);
            held_key(&mut s, "Control_L", true, Modifiers::default());
            assert_ne!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?} {preset}: Brush Ctrl is not PickLayer");
            if preset == "affinity" {
                assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "{platform:?}: Affinity Brush Ctrl holds Move");
            }
            held_key(&mut s, "Control_L", false, Modifiers::default());
            invoke(&mut s, CommandId::Move);
            held_key(&mut s, "Control_L", true, Modifiers::default());
            assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?} {preset}: Move Ctrl picks layer");
            held_key(&mut s, "Control_L", false, Modifiers::default());
            invoke(&mut s, CommandId::Crop);
            held_key(&mut s, "Control_L", true, Modifiers::default());
            assert_ne!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?} {preset}: Crop keeps Ctrl free");
            held_key(&mut s, "Control_L", false, Modifiers::default());
        }

        let mut s = session(platform);
        select_keymap(&mut s, "krita");
        held_key(&mut s, "r", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?}: Krita R holds PickLayer");
        held_key(&mut s, "r", false, Modifiers::default());
        assert_ne!(s.layer_interaction.tool, LayerCanvasTool::RotateView, "{platform:?}: Krita R does not activate RotateView");
        held_key(&mut s, "Shift_L", true, Modifiers { shift: true, ..Modifiers::default() });
        held_key(&mut s, " ", true, Modifiers { shift: true, ..Modifiers::default() });
        assert_eq!(s.navigation_mode(), Some(NavigationMode::Rotate), "{platform:?}: Krita Shift+Space still rotates");
        held_key(&mut s, " ", false, Modifiers { shift: true, ..Modifiers::default() });
        held_key(&mut s, "Shift_L", false, Modifiers::default());
    }
}

fn doc_to_surface(s: &UiSession<Recorder>, doc: [f32; 2]) -> [f32; 2] {
    let p = layer_core::Affine(s.state.camera.document_to_surface()).map(layer_core::Point { x: doc[0], y: doc[1] });
    [p.x, p.y]
}

fn surface_pen(
    s: &UiSession<Recorder>,
    seq: u64,
    time_ns: u64,
    phase: PenPhase,
    pos: [f32; 2],
    pressure: f32,
    tool: layer_engine::ToolKind,
) -> PenEvent {
    PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: time_ns,
        view_revision: s.state.camera.revision,
        surface_position: layer_core::Point { x: pos[0], y: pos[1] },
        pressure,
        tilt_radians: [0.; 2],
        twist_radians: 0.,
        distance: 0.,
        phase,
        tool,
        flags: layer_engine::SampleFlags::PRIMARY,
    }
}

fn send_contact(
    s: &mut UiSession<Recorder>,
    seq: &mut u64,
    time_ns: &mut u64,
    tool: layer_engine::ToolKind,
    points: &[(PenPhase, [f32; 2], f32)],
) {
    let kind = PointerKind::from(tool);
    for &(phase, doc_pos, pressure) in points {
        *seq += 1;
        *time_ns += 8_000_000;
        let pos = doc_to_surface(s, doc_pos);
        let ev = surface_pen(s, *seq, *time_ns, phase, pos, pressure, tool);
        if phase == PenPhase::Hover {
            s.cursor_input(Some(ev));
            continue;
        }
        let contact_phase = match phase {
            PenPhase::Down => ContactPhase::Down,
            PenPhase::Move => ContactPhase::Move,
            PenPhase::Up => ContactPhase::Up,
            PenPhase::Cancel => ContactPhase::Cancel,
            PenPhase::Hover => unreachable!(),
        };
        s.cursor_input(Some(ev));
        let reply = s
            .input(UiInput::Pointer {
                id: 1,
                phase: contact_phase,
                kind,
                button: PointerButton::Primary,
                position: pos,
                time_ns: *time_ns,
            })
            .unwrap();
        if reply.paint {
            s.pen(ev);
        }
    }
}

fn preview_segments(s: &UiSession<Recorder>) -> Vec<layer_render::CursorSegment> {
    let mut segments = Vec::new();
    s.append_layer_overlay(&mut segments);
    segments
}

fn assert_dabs_span_line(dabs: &[layer_render::Dab], start: [f32; 2], end: [f32; 2], label: &str) {
    assert!(!dabs.is_empty(), "{label}: expected dabs");
    let first = dabs.first().unwrap().center;
    let last = dabs.last().unwrap().center;
    let max_r = dabs.iter().map(|d| d.radii[0]).fold(0.0_f32, f32::max).max(1.0);
    assert!(
        (first.x - start[0]).hypot(first.y - start[1]) <= 0.5,
        "{label}: start mismatch first={first:?} expected={start:?}"
    );
    assert!(
        (last.x - end[0]).hypot(last.y - end[1]) <= max_r.max(1.5),
        "{label}: end mismatch last={last:?} expected={end:?} r={max_r}"
    );
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let len = dx.hypot(dy).max(1e-5);
    for dab in dabs {
        let cross = ((dab.center.x - start[0]) * dy - (dab.center.y - start[1]) * dx).abs() / len;
        assert!(cross <= 0.5, "{label}: dab {:?} off line {start:?}->{end:?} by {cross}", dab.center);
    }
}

#[test]
fn straight_line_from_last_stroke_previews_chains_tracks_history_and_cancels() {
    use layer_engine::ToolKind::{Mouse, Pen};
    let shift = Modifiers { shift: true, ..Modifiers::default() };
    for platform in Platform::ALL {
        let mut s = session(platform);
        let mut seq = 0u64;
        let mut t = 1_000_000_000u64;

        let reply = held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert!(reply.handled && reply.change.needs_present(), "{platform:?}: Shift wakes preview");
        assert_eq!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}");
        send_contact(&mut s, &mut seq, &mut t, Mouse, &[(PenPhase::Hover, [200., 200.], 0.)]);
        assert!(preview_segments(&s).is_empty(), "{platform:?}: no preview before any stroke");

        let a = [100., 120.];
        let b = [260., 180.];
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, a, 1.), (PenPhase::Move, b, 1.)],
        );
        assert_eq!(preview_segments(&s).len(), 1, "{platform:?}: Shift+drag without prior stroke previews press->pointer");
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.backend().dabs, 0, "{platform:?}: nothing painted before release");
        let undo_before = s.engine.undo_len();
        send_contact(&mut s, &mut seq, &mut t, Mouse, &[(PenPhase::Up, b, 0.)]);
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.undo_len(), undo_before + 1, "{platform:?}: one undo step");
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, a, b, "first press->release");
        let mouse_r = s.engine.backend().recorded_dabs[0].radii[0];
        assert!(
            s.engine.backend().recorded_dabs.iter().all(|d| (d.radii[0] - mouse_r).abs() < 1e-3),
            "{platform:?}: mouse line has even width"
        );

        let c = [360., 260.];
        send_contact(&mut s, &mut seq, &mut t, Mouse, &[(PenPhase::Hover, c, 0.)]);
        let hover = preview_segments(&s);
        assert_eq!(hover.len(), 1, "{platform:?}: hover preview runs from last end to pointer");
        let to_logical = s.document_to_logical();
        let expected_from = to_logical(layer_core::Point { x: b[0], y: b[1] });
        let expected_to = to_logical(layer_core::Point { x: c[0], y: c[1] });
        assert!((hover[0].from[0] - expected_from[0]).hypot(hover[0].from[1] - expected_from[1]) < 0.5);
        assert!((hover[0].to[0] - expected_to[0]).hypot(hover[0].to[1] - expected_to[1]) < 0.5);

        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, c, 1.), (PenPhase::Up, c, 0.)],
        );
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.undo_len(), undo_before + 2, "{platform:?}: chained Shift+click is one undo step");
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, b, c, "chained B->C");

        let d_mid = [420., 300.];
        let d_end = [460., 160.];
        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Pen,
            &[
                (PenPhase::Down, d_mid, 0.05),
                (PenPhase::Move, [440., 220.], 0.15),
                (PenPhase::Move, d_end, 0.08),
            ],
        );
        let drag_preview = preview_segments(&s);
        assert_eq!(drag_preview.len(), 1, "{platform:?}: Clip Studio Shift+drag preview while pen is down");
        let expected_d_end = to_logical(layer_core::Point { x: d_end[0], y: d_end[1] });
        assert!((drag_preview[0].to[0] - expected_d_end[0]).hypot(drag_preview[0].to[1] - expected_d_end[1]) < 0.5);
        assert!(s.engine.backend().recorded_dabs.is_empty(), "{platform:?}: pen drag paints nothing before release");

        held_key(&mut s, "Shift_L", false, shift);
        send_contact(&mut s, &mut seq, &mut t, Pen, &[(PenPhase::Up, d_end, 0.)]);
        s.frame(t, t).unwrap();
        let pen_dabs = s.engine.backend().recorded_dabs.clone();
        assert_dabs_span_line(&pen_dabs, c, d_end, "pen drag C->D with Shift released mid-drag");
        let pen_r = pen_dabs[0].radii[0];
        assert!(
            pen_dabs.iter().all(|d| (d.radii[0] - pen_r).abs() < 1e-3),
            "{platform:?}: pen line has even width across contact"
        );
        assert!(pen_r > 2.0 && pen_r < mouse_r - 0.5, "{platform:?}: pen line uses peak 0.15 pressure ({pen_r} vs mouse {mouse_r})");

        let near = |actual: Option<layer_core::Point>, expected: [f32; 2]| {
            actual.is_some_and(|p| (p.x - expected[0]).hypot(p.y - expected[1]) < 1e-3)
        };
        invoke(&mut s, CommandId::AddLayer);
        s.frame(t, t).unwrap();
        assert!(near(s.last_stroke_end(), d_end));
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Undo);
        s.frame(t, t).unwrap();
        assert!(near(s.last_stroke_end(), c), "{platform:?}: undo restores previous stroke end");
        invoke(&mut s, CommandId::Redo);
        s.frame(t, t).unwrap();
        assert!(near(s.last_stroke_end(), d_end), "{platform:?}: redo restores redone stroke end");
        invoke(&mut s, CommandId::Undo);
        s.frame(t, t).unwrap();

        let e = [220., 340.];
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, e, 1.), (PenPhase::Up, e, 0.)],
        );
        s.frame(t, t).unwrap();
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, c, e, "after undo starts from now-last end C");
        assert!(
            s.straight_line.history.len() <= s.engine.undo_len() + s.engine.redo_len() + 1,
            "{platform:?}: abandoned redo entries are pruned"
        );

        let before_cancel_undo = s.engine.undo_len();
        let before_cancel_end = s.last_stroke_end();
        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [300., 300.], 1.), (PenPhase::Move, [350., 320.], 1.)],
        );
        assert_eq!(preview_segments(&s).len(), 1);
        assert!(held_key(&mut s, "Escape", true, shift).handled);
        held_key(&mut s, "Escape", false, shift);
        send_contact(&mut s, &mut seq, &mut t, Mouse, &[(PenPhase::Up, [350., 320.], 0.)]);
        s.frame(t, t).unwrap();
        assert!(s.engine.backend().recorded_dabs.is_empty(), "{platform:?}: Escape cancels straight line");
        assert_eq!(s.engine.undo_len(), before_cancel_undo);
        assert_eq!(s.last_stroke_end(), before_cancel_end);

        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [300., 300.], 1.), (PenPhase::Move, [360., 310.], 1.)],
        );
        s.input(UiInput::Blur).unwrap();
        s.frame(t, t).unwrap();
        assert!(s.engine.backend().recorded_dabs.is_empty(), "{platform:?}: Blur cancels straight line");
        assert_eq!(s.engine.undo_len(), before_cancel_undo);
        assert_eq!(s.last_stroke_end(), before_cancel_end);

        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Pen,
            &[
                (PenPhase::Down, [300., 300.], 0.6),
                (PenPhase::Move, [360., 310.], 0.6),
                (PenPhase::Cancel, [360., 310.], 0.),
            ],
        );
        s.frame(t, t).unwrap();
        assert!(s.engine.backend().recorded_dabs.is_empty(), "{platform:?}: Cancel paints nothing");
        assert_eq!(s.engine.undo_len(), before_cancel_undo);
        assert_eq!(s.last_stroke_end(), before_cancel_end);

        let center = s.state.camera.view_center();
        s.gesture(center, center, 1.4, 0.65).unwrap();
        invoke(&mut s, CommandId::FlipHorizontal);
        let r_end = [310., 190.];
        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, r_end, 1.), (PenPhase::Up, r_end, 0.)],
        );
        s.frame(t, t).unwrap();
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, e, r_end, "rotated and flipped view");

        let fresh = layer_core::Document::new(
            layer_core::PortableId::random(),
            1000,
            1000,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        s.discard_closed_document(fresh, crate::BeginSource::Clean, false);
        assert_eq!(s.last_stroke_end(), None, "{platform:?}: new drawing clears last stroke end");
        send_contact(&mut s, &mut seq, &mut t, Mouse, &[(PenPhase::Hover, [200., 200.], 0.)]);
        assert!(preview_segments(&s).is_empty(), "{platform:?}: new drawing has no hover preview before a stroke");
        let n1 = [140., 140.];
        let n2 = [280., 240.];
        s.engine.backend_mut().recorded_dabs.clear();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, n1, 1.), (PenPhase::Move, n2, 1.), (PenPhase::Up, n2, 0.)],
        );
        s.frame(t, t).unwrap();
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, n1, n2, "new drawing starts at press");
        held_key(&mut s, "Shift_L", false, shift);
    }
}

#[test]
fn straight_line_reaches_both_ends_under_smoothing_and_keeps_even_speed_width_and_opacity() {
    use layer_engine::ToolKind::Pen;
    let mut seq = 0u64;
    let mut t = 2_000_000_000u64;
    let start = [120., 160.];
    let end = [420., 280.];

    for filter in [layer_core::InputFilter::Causal, layer_core::InputFilter::Ordered] {
        let mut s = session(Platform::Gtk);
        let mut brush = s.engine.configured_brush().clone();
        brush.diameter = 24.;
        brush.spacing = 0.08;
        brush.stabilization.filter = filter;
        brush.stabilization.strength = 1.0;
        brush.stabilization.pressure_smoothing = 1.0;
        if filter == layer_core::InputFilter::Ordered {
            let mut opts = brush.options.as_deref().cloned().unwrap_or_default();
            opts.motion = [1.0, 1.0, 1.0];
            brush.options = Some(std::sync::Arc::new(opts));
        }
        s.engine.set_brush(brush).unwrap();

        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Pen,
            &[
                (PenPhase::Down, start, 0.3),
                (PenPhase::Move, [260., 210.], 0.8),
                (PenPhase::Move, end, 0.2),
                (PenPhase::Up, end, 0.),
            ],
        );
        s.frame(t, t).unwrap();
        let dabs = s.engine.backend().recorded_dabs.clone();
        assert_dabs_span_line(&dabs, start, end, &format!("{filter:?} max smoothing"));
        let r0 = dabs[0].radii[0];
        assert!(
            dabs.iter().all(|d| (d.radii[0] - r0).abs() < 1e-3),
            "{filter:?}: even width under max smoothing"
        );
        held_key(&mut s, "Shift_L", false, Modifiers { shift: true, ..Modifiers::default() });
    }

    for filter in [layer_core::InputFilter::Causal, layer_core::InputFilter::Ordered] {
        let mut s = session(Platform::Gtk);
        let mut brush = s.engine.configured_brush().clone();
        brush.contact = None;
        brush.diameter = 40.;
        brush.spacing = 0.08;
        brush.stabilization.filter = filter;
        brush.stabilization.strength = 1.0;
        brush.mappings = std::sync::Arc::from([
            layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::Speed,
                target: layer_core::BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.,
                input_max: 2000.,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            },
            layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::Speed,
                target: layer_core::BrushTarget::Flow,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.,
                input_max: 2000.,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            },
            layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::Speed,
                target: layer_core::BrushTarget::Opacity,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.,
                input_max: 2000.,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            },
        ]);
        s.engine.set_brush(brush).unwrap();
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Pen,
            &[(PenPhase::Down, start, 1.), (PenPhase::Move, end, 1.), (PenPhase::Up, end, 0.)],
        );
        s.frame(t, t).unwrap();
        let dabs = s.engine.backend().recorded_dabs.clone();
        assert_dabs_span_line(&dabs, start, end, &format!("speed-mapped {filter:?} brush"));
        let r0 = dabs[0].radii[0];
        let f0 = dabs[0].flow;
        assert!(dabs.iter().all(|d| (d.radii[0] - r0).abs() < 1e-3), "{filter:?}: speed-mapped diameter stays even: {r0}");
        assert!(dabs.iter().all(|d| (d.flow - f0).abs() < 1e-3), "{filter:?}: speed-mapped flow/opacity stays even: {f0}");
        if filter == layer_core::InputFilter::Causal {
            assert!(r0 > 4.5 && r0 < 19.5, "causal speed is ordinary, not zero or infinite: radius={r0}");
            assert!(f0 > 0.25 && f0 < 0.95, "causal flow/opacity reflects ordinary speed, not zero or infinite: flow={f0}");
        }
        held_key(&mut s, "Shift_L", false, Modifiers { shift: true, ..Modifiers::default() });
    }

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::BulletTip as u32 }).unwrap();
    held_key(&mut s, "Shift_L", true, Modifiers::default());
    send_contact(
        &mut s,
        &mut seq,
        &mut t,
        Pen,
        &[(PenPhase::Down, start, 1.), (PenPhase::Move, end, 1.), (PenPhase::Up, end, 0.)],
    );
    s.frame(t, t).unwrap();
    let bullet_dabs = s.engine.backend().recorded_dabs.clone();
    assert_dabs_span_line(&bullet_dabs, start, end, "BulletTip speed-mapped preset");
    let bf0 = bullet_dabs[0].flow;
    assert!(bullet_dabs.iter().all(|d| (d.flow - bf0).abs() < 1e-3), "BulletTip flow stays even: {bf0}");
    assert!(bf0 > 0.91 && bf0 < 1.13, "BulletTip flow reflects ordinary speed, not zero or max: {bf0}");
    held_key(&mut s, "Shift_L", false, Modifiers { shift: true, ..Modifiers::default() });
}

#[test]
fn straight_line_works_across_brush_tools_targets_and_keymaps() {
    use layer_engine::ToolKind::Mouse;
    let shift = Modifiers { shift: true, ..Modifiers::default() };
    for platform in Platform::ALL {
        let mut s = session(platform);
        let mut seq = 0u64;
        let mut t = 3_000_000_000u64;

        s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Monoline as u32 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.5 }).unwrap();
        let cmd_shift = Modifiers { command: true, shift: true, alt: false };
        let primary = if platform.apple() { "Meta_L" } else { "Control_L" };
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}");
        held_key(&mut s, " ", true, shift);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::Rotate), "{platform:?}: Shift+Space still rotates");
        held_key(&mut s, " ", false, shift);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}");
        held_key(&mut s, primary, true, cmd_shift);
        assert_eq!(s.navigation_mode(), Some(NavigationMode::PickLayer), "{platform:?}: Ctrl+Shift still selects layer");
        held_key(&mut s, primary, false, shift);
        let hardness_before = s.state.tool_settings.iter().find(|f| f.id == "hardness").unwrap().value;
        assert!(held_key(&mut s, "[", true, shift).handled, "{platform:?}: Shift+[ still steps hardness");
        held_key(&mut s, "[", false, shift);
        let hardness_after = s.state.tool_settings.iter().find(|f| f.id == "hardness").unwrap().value;
        assert!(hardness_after < hardness_before, "{platform:?}: Shift+[ decreased hardness");
        held_key(&mut s, "Shift_L", false, shift);

        invoke(&mut s, CommandId::SelectionBrush);
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert_ne!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: Selection Brush keeps Shift for add");
        held_key(&mut s, "Shift_L", false, shift);

        for tool_cmd in [CommandId::Gradient, CommandId::Fill, CommandId::Move, CommandId::Crop] {
            invoke(&mut s, tool_cmd);
            held_key(&mut s, "Shift_L", true, Modifiers::default());
            assert_ne!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: {tool_cmd:?} keeps Shift free");
            held_key(&mut s, "Shift_L", false, shift);
            if tool_cmd == CommandId::Crop {
                invoke(&mut s, CommandId::CancelTransform);
            }
        }

        for (tool_cmd, expected_start, target_end) in [
            (CommandId::Eraser, [150., 150.], [300., 220.]),
            (CommandId::Blend, [300., 220.], [160., 240.]),
        ] {
            invoke(&mut s, tool_cmd);
            let undo = s.engine.undo_len();
            s.engine.backend_mut().recorded_dabs.clear();
            held_key(&mut s, "Shift_L", true, Modifiers::default());
            assert_eq!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: {tool_cmd:?}");
            send_contact(
                &mut s,
                &mut seq,
                &mut t,
                Mouse,
                &[(PenPhase::Down, expected_start, 1.), (PenPhase::Move, target_end, 1.), (PenPhase::Up, target_end, 0.)],
            );
            held_key(&mut s, "Shift_L", false, shift);
            s.frame(t, t).unwrap();
            assert_eq!(s.engine.undo_len(), undo + 1, "{platform:?}: {tool_cmd:?} commits one undo step");
            assert_dabs_span_line(&s.engine.backend().recorded_dabs, expected_start, target_end, &format!("{tool_cmd:?}"));
        }

        invoke(&mut s, CommandId::Pen);
        let active_id = occurrence_token(s.engine.document().working.occurrence.unwrap());
        s.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: active_id, replace: false } }).unwrap();
        assert!(s.engine.document().working.target.is_some_and(layer_core::SourceTarget::is_coverage));
        let mask_undo = s.engine.undo_len();
        s.engine.backend_mut().recorded_dabs.clear();
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [300., 160.], 1.), (PenPhase::Up, [300., 160.], 0.)],
        );
        held_key(&mut s, "Shift_L", false, shift);
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.undo_len(), mask_undo + 1, "{platform:?}: layer mask straight line commits one undo step");
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, [160., 240.], [300., 160.], "layer mask");
        invoke(&mut s, CommandId::EditLayerContent);

        invoke(&mut s, CommandId::SelectAll);
        let sel_undo = s.engine.undo_len();
        s.engine.backend_mut().recorded_dabs.clear();
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [200., 260.], 1.), (PenPhase::Up, [200., 260.], 0.)],
        );
        held_key(&mut s, "Shift_L", false, shift);
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.undo_len(), sel_undo + 1, "{platform:?}: active selection straight line commits one undo step");
        assert_dabs_span_line(&s.engine.backend().recorded_dabs, [300., 160.], [200., 260.], "active selection");
        invoke(&mut s, CommandId::Deselect);

        invoke(&mut s, CommandId::QuickMask);
        s.engine.backend_mut().selection_updates.clear();
        let qm_undo = s.engine.undo_len();
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        assert_eq!(s.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: Quick Mask");
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [320., 180.], 1.), (PenPhase::Up, [320., 180.], 0.)],
        );
        held_key(&mut s, "Shift_L", false, shift);
        s.frame(t, t).unwrap();
        assert!(!s.engine.backend().selection_updates.is_empty(), "{platform:?}: Quick Mask straight line paints selection");
        let qm_id = s.engine.backend().selection_updates.last().unwrap().id;
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: qm_id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff]).unwrap(),
            ),
        });
        t += 16_000_000;
        s.frame(t, t).unwrap();
        assert_eq!(s.engine.undo_len(), qm_undo + 1, "{platform:?}: Quick Mask straight line commits one undo step");
        invoke(&mut s, CommandId::ReturnToArtwork);

        invoke(&mut s, CommandId::NewVectorLayer);
        s.frame(t, t).unwrap();
        let vector_layer = s.engine.document().working.occurrence.unwrap();
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [100., 100.], 1.), (PenPhase::Move, [200., 100.], 1.), (PenPhase::Up, [200., 100.], 0.)],
        );
        let paths_before = s.engine.document().scene().vector_layer(vector_layer).unwrap().paths().count();
        let undo_before = s.engine.undo_len();
        held_key(&mut s, "Shift_L", true, Modifiers::default());
        send_contact(
            &mut s,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [200., 260.], 1.), (PenPhase::Up, [200., 260.], 0.)],
        );
        held_key(&mut s, "Shift_L", false, shift);
        assert_eq!(s.engine.undo_len(), undo_before + 1, "{platform:?}: vector straight line is one undo step");
        assert!(
            s.engine.document().scene().vector_layer(vector_layer).unwrap().paths().count() > paths_before,
            "{platform:?}: vector straight line adds path"
        );

        let mut ks = session(platform);
        ks.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
        ks.dispatch(UiAction::Preferences { action: PreferenceAction::SelectKeymap { id: "krita".into() } }).unwrap();
        ks.dispatch(UiAction::CloseSettings).unwrap();
        held_key(&mut ks, "Shift_L", true, Modifiers::default());
        assert_eq!(ks.navigation_mode(), Some(NavigationMode::BrushDiameter), "{platform:?}: Krita Shift keeps brush size");
        held_key(&mut ks, "Shift_L", false, shift);
        held_key(&mut ks, "v", true, Modifiers::default());
        assert_eq!(ks.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: Krita V holds StraightLine");
        let undo = ks.engine.undo_len();
        send_contact(
            &mut ks,
            &mut seq,
            &mut t,
            Mouse,
            &[(PenPhase::Down, [120., 120.], 1.), (PenPhase::Move, [240., 200.], 1.), (PenPhase::Up, [240., 200.], 0.)],
        );
        held_key(&mut ks, "v", false, Modifiers::default());
        ks.frame(t, t).unwrap();
        assert_eq!(ks.engine.undo_len(), undo + 1, "{platform:?}: Krita V paints straight line");
        assert_dabs_span_line(&ks.engine.backend().recorded_dabs, [120., 120.], [240., 200.], "Krita V");
        invoke(&mut ks, CommandId::Move);
        held_key(&mut ks, "v", true, Modifiers::default());
        assert_ne!(ks.navigation_mode(), Some(NavigationMode::StraightLine), "{platform:?}: Krita V stays off on Move tool");
        held_key(&mut ks, "v", false, Modifiers::default());
    }
}
