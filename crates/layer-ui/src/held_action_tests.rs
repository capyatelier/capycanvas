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
        s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true }).unwrap();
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
        settings.conflict(&CommandId::Undo.shortcut_id(), &bracket, platform).map(|d| d.id).as_deref(),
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
        settings.conflict(&CommandId::Undo.shortcut_id(), &alt, platform).map(|d| d.id),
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
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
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
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false });
    assert_eq!(s.preferences().unwrap().modifier_editor.unwrap().label, "Alt", "confirming opens the existing key");
    preference(&mut s, PreferenceAction::AddModifierKey);
    held_key(&mut s, "e", true, Modifiers::default());
    assert_eq!(s.preferences().unwrap().capture.unwrap().conflict.as_deref(), Some("Eraser"), "keys used by shortcuts conflict");
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: true });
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
        p.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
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
        assert_eq!(s.navigation_mode(), Some(NavigationMode::BrushSize), "{platform:?}: Krita Shift resizes brush");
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
