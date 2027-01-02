fn pump_live_dabs(s: &mut UiSession<Recorder>, now_ns: u64) {
    while let Some(job) = s.take_live_edit_dab_job() {
        let id = job.id;
        let out = job.run();
        let _ = s.complete_live_edit_dab_job(id, out, now_ns);
    }
}

fn drain_live_settle(s: &mut UiSession<Recorder>, start_ns: u64) {
    let mut now = start_ns;
    live_frame(s, now);
    while s.engine.live_edit_settle_pending() {
        now += 16_000_000;
        live_frame(s, now);
    }
}

fn live_frame(s: &mut UiSession<Recorder>, now_ns: u64) {
    pump_live_dabs(s, now_ns);
    s.frame(now_ns, now_ns).unwrap();
    pump_live_dabs(s, now_ns);
}

fn draw_live_stroke(s: &mut UiSession<Recorder>, start_ns: u64) {
    let mut ts = start_ns;
    for (phase, pos) in [
        (PenPhase::Down, [160.0, 160.0]),
        (PenPhase::Move, [210.0, 175.0]),
        (PenPhase::Move, [260.0, 190.0]),
        (PenPhase::Up, [260.0, 190.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    live_frame(s, ts);
    live_frame(s, ts + 16_000_000);
}

fn test_setting_action(id: &str, phase: ContactPhase, value: f32) -> UiAction {
    UiAction::ToolSettingContact { id: id.into(), phase, value: Some(value), gesture_id: 0 }
}

fn test_setting_ref(s: &mut UiSession<Recorder>, surface: ControlSurface, id: &str) -> ControlRef {
    s.test_controls().find_action(surface, &test_setting_action(id, ContactPhase::Down, 0.0)).unwrap()
}

fn select_dry_paintbrush(s: &mut UiSession<Recorder>) {
    s.dispatch(UiAction::SelectBrush {
        id: DefaultBrushPreset::Paintbrush as u32,
    })
    .unwrap();
}

#[test]
fn edit_last_stroke_available_and_works_on_web_and_native() {
    for platform in [Platform::Web, Platform::WebApple, Platform::Gtk] {
        let mut s = session(platform);
        select_dry_paintbrush(&mut s);
        assert!(s.state.command_available(CommandId::EditLastStroke), "{platform:?}");
        assert!(
            s.state
                .tool_actions
                .iter()
                .any(|a| a.command == CommandId::EditLastStroke && a.checkable),
            "{platform:?}"
        );
    }

    let mut web = session(Platform::Web);
    select_dry_paintbrush(&mut web);
    draw_live_stroke(&mut web, 1_000_000_000);
    let rev_before = web.engine.document().revision;
    invoke(&mut web, CommandId::EditLastStroke);
    assert!(web.command(CommandId::EditLastStroke).selected);

    let size_ref = test_setting_ref(&mut web, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(1);
    web.dispatch(ControlInput::down(size_ref, cid, web.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 24.0)))
        .unwrap();
    web.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 64.0)))
        .unwrap();
    live_frame(&mut web, 1_200_000_000);
    assert!(
        web.engine.backend().live_preview_submits > 0,
        "Web slider drag emits a GPU-only preview frame"
    );
    assert_eq!(
        web.engine.backend().live_settle_submits,
        0,
        "Preview drag must not schedule a tile capture or settle readback"
    );
    assert!(
        !web.engine.live_edit_settle_pending(),
        "Preview drag must not leave a settle pending"
    );

    web.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 64.0)))
        .unwrap();
    live_frame(&mut web, 1_250_000_000);
    live_frame(&mut web, 1_300_000_000);
    assert!(!web.engine.live_edit_settle_pending());
    assert!(web.engine.backend().live_settle_submits > 0);
    assert!(web.engine.document().revision > rev_before);

    invoke(&mut web, CommandId::Undo);
    assert!(!web.engine.can_undo());
    assert!(web.engine.can_redo());
}

#[test]
fn edit_last_stroke_stalled_readback_keeps_ui_responsive_on_web() {
    let mut web = session(Platform::Web);
    select_dry_paintbrush(&mut web);
    draw_live_stroke(&mut web, 1_000_000_000);
    invoke(&mut web, CommandId::EditLastStroke);
    web.engine.backend_mut().hold_captures = true;

    let size_ref = test_setting_ref(&mut web, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(7);
    web.dispatch(ControlInput::down(size_ref, cid, web.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 48.0)))
        .unwrap();
    web.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 72.0)))
        .unwrap();
    live_frame(&mut web, 1_100_000_000);
    assert!(web.engine.live_edit_settle_pending());
    assert_eq!(web.engine.backend().held_publications.len(), 1);

    for step in 1..=10 {
        let now = 1_100_000_000 + step * 16_000_000;
        live_frame(&mut web, now);
    }
    web.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
    web.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    assert!(web.brush_settings.is_some());
    assert!(web.engine.live_edit_settle_pending());

    web.engine.backend_mut().hold_captures = false;
    live_frame(&mut web, 1_400_000_000);
    assert!(!web.engine.live_edit_settle_pending());
}

#[test]
fn edit_last_stroke_presentation_auto_off_and_invoke_opens_brush_settings() {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| {
        let _ = m.workspace.layout.reveal_after(Panel::ToolSettings, Panel::Sizes);
    })
    .unwrap();
    select_dry_paintbrush(&mut s);
    assert!(s.panel_visible(Panel::ToolSettings));

    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);
    assert!(s.brush_settings.is_none());

    let tool_group = s.state.workspace.layout.panel_group(Panel::ToolSettings).unwrap();
    s.dispatch(UiAction::SelectPanelTab {
        group: tool_group,
        panel: Panel::Sizes,
    })
    .unwrap();
    assert!(!s.panel_visible(Panel::ToolSettings));
    assert!(!s.command(CommandId::EditLastStroke).selected);

    s.dispatch(UiAction::SelectPanelTab {
        group: tool_group,
        panel: Panel::ToolSettings,
    })
    .unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);

    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.workspace.zen_mode);
    assert!(!s.panel_visible(Panel::ToolSettings));
    assert!(!s.command(CommandId::EditLastStroke).selected);

    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.brush_settings.is_some());
    assert!(s.state.brush_settings.as_ref().and_then(|v| v.edit_last_stroke.as_ref()).is_some_and(|b| b.active));
    assert!(s.command(CommandId::EditLastStroke).selected);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(!s.command(CommandId::EditLastStroke).selected);

    invoke(&mut s, CommandId::ZenMode);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);
    invoke(&mut s, CommandId::Move);
    assert!(s.state.brush_settings.as_ref().is_some_and(|v| !v.available && v.edit_last_stroke.is_none()));
    assert!(!s.command(CommandId::EditLastStroke).selected);

    select_dry_paintbrush(&mut s);
    let painter_ws = WorkspaceState {
        layout: WorkspacePreset::Painter.layout(Platform::Gtk),
        ..WorkspaceState::for_platform(Platform::Gtk)
    };
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(painter_ws) }).unwrap();
    assert!(!s.panel_visible(Panel::ToolSettings));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
    assert!(
        s.state.brush_settings.as_ref().is_some_and(|v| v.edit_last_stroke.is_none()),
        "Brushes page must not present EditLastStroke"
    );
    assert!(
        s.command(CommandId::EditLastStroke).selected,
        "BackToLibrary within the same drawer keeps EditLastStroke ON"
    );
    let current_brush = s.state.brush.preset;
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: current_brush } }).unwrap();
    assert!(
        s.command(CommandId::EditLastStroke).selected,
        "returning from Brushes to Brush Settings keeps EditLastStroke ON"
    );
    assert!(
        s.state
            .brush_settings
            .as_ref()
            .and_then(|v| v.edit_last_stroke.as_ref())
            .is_some_and(|bar| bar.active)
    );
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
    assert!(s.command(CommandId::EditLastStroke).selected);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(
        !s.command(CommandId::EditLastStroke).selected,
        "closing Brush Library in Painter workspace without ToolSettings turns EditLastStroke OFF"
    );
}

#[test]
fn edit_last_stroke_slider_drag_records_one_brush_undo_step_and_one_document_step() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);

    draw_live_stroke(&mut s, 100_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    let doc_checkpoint_after_stroke = s.engine.checkpoint();
    let initial_size = s.engine.configured_brush().diameter;
    let size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(42);

    s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, initial_size)))
        .unwrap();
    s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 54.0)))
        .unwrap();
    live_frame(&mut s, 200_000_000);
    assert!(s.engine.backend().live_preview_submits >= 1);
    assert!(!s.brush_history.can(false));

    s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 54.0)))
        .unwrap();
    live_frame(&mut s, 220_000_000);
    live_frame(&mut s, 240_000_000);
    assert!(s.engine.backend().live_settle_submits >= 1);
    assert!(s.brush_history.can(false));
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, 54.0);

    let settles_before_undo = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    live_frame(&mut s, 260_000_000);
    live_frame(&mut s, 280_000_000);
    assert!(!s.brush_history.can(false));
    assert!(s.brush_history.can(true));
    assert_eq!(s.engine.configured_brush().diameter, initial_size);
    assert!(s.engine.backend().live_settle_submits > settles_before_undo);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, initial_size);

    let settles_before_redo = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    live_frame(&mut s, 285_000_000);
    live_frame(&mut s, 290_000_000);
    assert!(s.brush_history.can(false));
    assert_eq!(s.engine.configured_brush().diameter, 54.0);
    assert!(s.engine.backend().live_settle_submits > settles_before_redo);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, 54.0);

    invoke(&mut s, CommandId::Undo);
    assert_ne!(s.engine.checkpoint(), doc_checkpoint_after_stroke);
    assert!(!s.command(CommandId::Undo).enabled);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    draw_live_stroke(&mut s, 300_000_000);
    let undo_before_closed_drag = s.brush_history.can(false);
    let size_ref2 = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid2 = UiSession::<Recorder>::test_contact_id(43);
    s.dispatch(ControlInput::down(size_ref2, cid2, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 22.0))).unwrap();
    s.dispatch(ControlInput::moved(cid2, test_setting_action("size", ContactPhase::Move, 64.0))).unwrap();
    s.dispatch(ControlInput::up(cid2, test_setting_action("size", ContactPhase::Up, 64.0))).unwrap();
    assert_eq!(s.brush_history.can(false), undo_before_closed_drag);
}

#[test]
fn edit_last_stroke_keeps_each_released_preview_until_its_settled_stroke_is_drawn() {
    use layer_render::LiveEditFrameMode::{Preview, Restore, Settle};
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 100_000_000);
    let mut now = 200_000_000;
    let mut frame = |s: &mut UiSession<Recorder>| {
        now += 16_000_000;
        s.frame(now, now).unwrap();
        s.engine.backend().live_edit_frame.map(|frame| frame.mode)
    };
    let mut settle = |s: &mut UiSession<Recorder>| {
        let waiting = frame(s);
        pump_live_dabs(s, 0);
        let drawn = frame(s);
        while s.engine.live_edit_settle_pending() {
            frame(s);
        }
        (waiting, drawn)
    };
    let contact = |s: &mut UiSession<Recorder>, gesture_id: u64, id: &str, phase, value| {
        let cid = UiSession::<Recorder>::test_contact_id(gesture_id);
        let action = match phase {
            ContactPhase::Down => {
                let source = test_setting_ref(s, ControlSurface::BrushSettings, id);
                ControlInput::down(source, cid, s.state.phone.turn_generation, test_setting_action(id, ContactPhase::Down, value))
            }
            ContactPhase::Move => ControlInput::moved(cid, test_setting_action(id, ContactPhase::Move, value)),
            ContactPhase::Up => ControlInput::up(cid, test_setting_action(id, ContactPhase::Up, value)),
            ContactPhase::Cancel => ControlInput::cancel(cid),
        };
        s.dispatch(action).unwrap();
    };

    let wet = ["dilution", "charge", "attack", "pull", "charge_depletion", "blur", "wetness_jitter"];
    for (gesture, setting) in (1..).zip(brush_sliders(&s)) {
        let to = |position| {
            let operation = NumericOperation::Position { position };
            setting.numeric.resolve(f64::from(setting.value), operation).unwrap().value as f32
        };
        let value = if (to(0.6) - setting.value).abs() > f32::EPSILON { to(0.6) } else { to(0.5) };
        contact(&mut s, gesture, setting.id, ContactPhase::Down, setting.value);
        contact(&mut s, gesture, setting.id, ContactPhase::Move, value);
        live_frame(&mut s, 0);
        while s.engine.live_edit_work_pending() {
            live_frame(&mut s, 0);
        }
        if !s.engine.live_edit_preview_active() {
            assert!(wet.contains(&setting.id), "{} previews", setting.id);
            contact(&mut s, gesture, setting.id, ContactPhase::Cancel, value);
            continue;
        }
        let strip = strip_brush(&s);
        contact(&mut s, gesture, setting.id, ContactPhase::Up, value);
        assert!(strip_brush(&s) == strip, "{}: the preview strip keeps the released brush", setting.id);
        let shown = brush_sliders(&s).into_iter().find(|shown| shown.id == setting.id).unwrap().value;
        assert_eq!(shown, value, "{}: the slider keeps the released value", setting.id);
        assert_eq!(settle(&mut s), (Some(Preview), Some(Settle)), "{}", setting.id);
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        assert_eq!(settle(&mut s), (None, Some(Settle)), "undo {}", setting.id);
    }

    s.set_viewport([390., 844.], [390, 844]).unwrap();
    if !s.edit_last_stroke.enabled {
        invoke(&mut s, CommandId::EditLastStroke);
    }
    let size = s.engine.configured_brush().diameter;
    let rail_ref = s.test_controls().resolve_phone_slider(0).unwrap().edit;
    let rail_cid = UiSession::<Recorder>::test_contact_id(1000);
    s.dispatch(ControlInput::down(rail_ref, rail_cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, size))).unwrap();
    s.dispatch(ControlInput::moved(rail_cid, test_setting_action("size", ContactPhase::Move, 64.0))).unwrap();
    live_frame(&mut s, 0);
    s.dispatch(ControlInput::up(rail_cid, test_setting_action("size", ContactPhase::Up, 64.0))).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(settle(&mut s), (Some(Preview), Some(Settle)), "phone slider, then the mode turned off");
    s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);

    let key = crate::BrushCurveKey::Input(crate::PenInput::Pressure);
    let curve_target = crate::CurveEditorTarget::BrushInput { key };
    let curve_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &UiAction::CurveEditor {
        target: curve_target.clone(),
        action: crate::CurveEditorAction::Reset,
    }).unwrap();
    for (i, use_reset) in [false, true].into_iter().enumerate() {
        let epoch = s.brush_settings.as_ref().unwrap().curve_epoch;
        let cid = UiSession::<Recorder>::test_contact_id(1010 + i as u64);
        if use_reset { s.dispatch(ControlInput::tap(curve_ref)).unwrap(); }
        s.dispatch(ControlInput::down(curve_ref, cid, s.state.phone.turn_generation, UiAction::CurveEditor {
            target: curve_target.clone(), action: curve_contact(epoch, ContactPhase::Down, 25.0),
        })).unwrap();
        s.dispatch(ControlInput::moved(cid, UiAction::CurveEditor {
            target: curve_target.clone(), action: curve_contact(epoch, ContactPhase::Move, 15.0),
        })).unwrap();
        live_frame(&mut s, 0);
        if use_reset {
            let fb = ControlInput::Up {
                id: cid,
                action: Box::new(UiAction::CurveEditor { target: curve_target.clone(), action: curve_contact(epoch, ContactPhase::Up, 15.0) }),
            };
            s.dispatch(ControlInput::double_tap(curve_ref, UiAction::CurveEditor {
                target: curve_target.clone(), action: crate::CurveEditorAction::Reset,
            }, Some(fb))).unwrap();
        } else {
            s.dispatch(ControlInput::up(cid, UiAction::CurveEditor {
                target: curve_target.clone(), action: curve_contact(epoch, ContactPhase::Up, 15.0),
            })).unwrap();
        }
        let expected = if use_reset { (Some(Restore), Some(Settle)) } else { (Some(Preview), Some(Settle)) };
        assert_eq!(settle(&mut s), expected, "response curve use_reset={use_reset}");
    }

    for action in [
        UiAction::SetToolSetting { id: "size".into(), value: 61.0 },
        UiAction::SetBrushOpacity { value: 0.4 },
        UiAction::Invoke { command: CommandId::TaperFixed },
        UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } },
    ] {
        s.dispatch(action.clone()).unwrap();
        assert_eq!(settle(&mut s), (None, Some(Settle)), "{action:?} has no preview to keep");
    }
}

fn curve_contact(epoch: u64, phase: ContactPhase, y: f32) -> crate::CurveEditorAction {
    crate::CurveEditorAction::Contact { epoch, phase, point: [50.0, y], extent: [100.0, 100.0], pick_radius: None, contact: None }
}

fn brush_sliders(s: &UiSession<Recorder>) -> Vec<ToolSetting> {
    let rows = s.state.brush_settings.as_ref().unwrap().sections.iter().flat_map(|group| &group.rows).filter(|row| row.enabled).map(|row| &row.setting);
    rows.flat_map(|setting| std::iter::once(setting).chain(setting.details.dynamics.iter().map(|dynamic| &dynamic.setting)))
        .cloned()
        .collect()
}

fn strip_brush(s: &UiSession<Recorder>) -> layer_core::BrushSnapshot {
    let mut brush = s.shown_brush();
    let mut mappings = brush.mappings.to_vec();
    mappings.sort_by_key(|mapping| format!("{:?}", (mapping.target, mapping.sensor)));
    brush.mappings = mappings.into();
    brush
}

#[test]
fn edit_last_stroke_reset_applies_explicit_default_and_cancel_leaves_no_history() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 100_000_000);

    let default_hardness = s.engine.configured_brush().hardness;
    let target_hardness = if (default_hardness - 0.25).abs() > 0.1 { 0.25 } else { 0.8 };
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: target_hardness }).unwrap();
    live_frame(&mut s, 150_000_000);
    live_frame(&mut s, 170_000_000);
    assert!((s.engine.live_edit_accepted_brush().unwrap().hardness - target_hardness).abs() < 1e-4);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "hardness".into() } }).unwrap();
    live_frame(&mut s, 190_000_000);
    live_frame(&mut s, 210_000_000);
    assert!((s.engine.live_edit_accepted_brush().unwrap().hardness - default_hardness).abs() < 1e-4);

    let size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(99);
    let before_size = s.engine.configured_brush().diameter;
    let before_step = s.brush_history.latest_step_id();
    s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, before_size)))
        .unwrap();
    s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 88.0)))
        .unwrap();
    live_frame(&mut s, 230_000_000);
    s.dispatch(ControlInput::cancel(cid))
        .unwrap();
    live_frame(&mut s, 250_000_000);
    assert_eq!(s.engine.configured_brush().diameter, before_size);
    assert_eq!(s.brush_history.latest_step_id(), before_step);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, before_size);
}

#[test]
fn edit_last_stroke_invalidation_matrix_and_color_keeps_original() {
    let fresh = || {
        let mut s = session(Platform::Gtk);
        select_dry_paintbrush(&mut s);
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        draw_live_stroke(&mut s, 100_000_000);
        assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
        s
    };

    let mut s = fresh();
    let orig_color = s.engine.live_edit_accepted_brush().unwrap().color_rgba_linear;
    let settles = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::SetColor { rgba: [0.0, 0.9, 0.1, 1.0] }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
    live_frame(&mut s, 200_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    assert_eq!(s.engine.backend().live_settle_submits, settles);
    s.dispatch(UiAction::SetBrushSize { value: 52.0 }).unwrap();
    live_frame(&mut s, 220_000_000);
    live_frame(&mut s, 240_000_000);
    let redrawn = s.engine.live_edit_accepted_brush().unwrap();
    assert_eq!(redrawn.diameter, 52.0);
    assert_eq!(
        redrawn.color_rgba_linear, orig_color,
        "next live redraw after changing foreground color must preserve the stroke's frozen color"
    );

    let mut s = fresh();
    invoke(&mut s, CommandId::EditLastStroke);
    s.dispatch(UiAction::SetBrushSize { value: 44.0 }).unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    s.dispatch(UiAction::SetToolSetting { id: "timed_emission".into(), value: 12.0 }).unwrap();
    live_frame(&mut s, 200_000_000);
    live_frame(&mut s, 220_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().path.continuous_rate_hz, 12.0);

    let mut s = fresh();
    s.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.5 }).unwrap();
    live_frame(&mut s, 200_000_000);
    live_frame(&mut s, 220_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().wet_mix.dilution, 0.5);

    let mut s = fresh();
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    invoke(&mut s, CommandId::AddLayer);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    invoke(&mut s, CommandId::SelectAll);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    let layer_id = s.state.layers[0].id;
    s.dispatch(UiAction::SetLayerVisibility { id: layer_id, visible: false }).unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    let layer_id = s.state.layers[0].id;
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: layer_id, value: true } }).unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    let layer_id = s.state.layers[0].id;
    s.dispatch(UiAction::Layer { action: LayerAction::AlphaLock { id: layer_id, value: true } }).unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    let mut s = fresh();
    s.state.requests.clear();
    assert!(s.can_park_document());
    s.park_document().unwrap();
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
    assert!(!s.command(CommandId::EditLastStroke).selected);
}

#[test]
fn the_brush_editor_hint_points_at_the_canvas_beside_it() {
    let l = Localizer::shared(UiLanguage::English);
    for (bounds, viewport, phone, expected) in [
        ([780., 56., 596., 800.], [1400., 900.], false, "← Draw on the canvas to try"),
        ([24., 56., 596., 800.], [1400., 900.], false, "Draw on the canvas to try →"),
        ([0., 420., 390., 424.], [390., 844.], true, "↑ Draw on the canvas to try"),
        ([444., 0., 400., 390.], [844., 390.], true, "← Draw on the canvas to try"),
    ] {
        let [x, y, width, height] = bounds;
        assert_eq!(crate::brush_settings::pad_hint(Bounds { x, y, width, height }, Some(viewport), phone, &l).as_ref(), expected);
    }
}

#[test]
fn edit_last_stroke_outline_label_search_alias_and_removed_framing_statuses() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.pad_hint.as_ref(), "← Draw on the canvas to try");
    let bar = view.edit_last_stroke.as_ref().unwrap();
    assert!(!bar.active);
    assert_eq!(bar.label.as_ref(), "Update last stroke");
    assert_eq!(bar.status, None);

    invoke(&mut s, CommandId::EditLastStroke);
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.pad_hint.as_ref(), "← Draw on the canvas to try");
    let bar = view.edit_last_stroke.as_ref().unwrap();
    assert!(bar.active);
    assert_eq!(bar.label.as_ref(), "Update last stroke");
    assert_eq!(bar.status, None);

    draw_live_stroke(&mut s, 100_000_000);
    let mut segments = Vec::new();
    s.append_layer_overlay(&mut segments);
    assert_eq!(segments.len(), 4);

    live_frame(&mut s, 700_000_000);
    segments.clear();
    s.append_layer_overlay(&mut segments);
    assert!(segments.is_empty());

    s.state.camera.translation[0] += 10_000.0;
    s.sync_camera();
    s.refresh_brush_settings();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.pad_hint.as_ref(), "← Draw on the canvas to try");
    let bar = view.edit_last_stroke.as_ref().unwrap();
    assert_eq!(bar.status, None);

    invoke(&mut s, CommandId::SearchCommands);
    s.dispatch(UiAction::CommandSearch {
        action: crate::CommandSearchAction::Query { text: "edit last stroke".into() },
    })
    .unwrap();
    let search = s.state.command_search.as_ref().unwrap();
    assert!(
        search.results.iter().any(|r| {
            r.id == "command.edit_last_stroke" && r.label == "Update last stroke"
        }),
        "command search for 'edit last stroke' must find Update last stroke: {:?}",
        search.results,
    );
}

#[test]
fn edit_last_stroke_bubble_rings_and_curve_drags_preview_settle_and_cancel() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 100_000_000);

    let key = crate::BrushCurveKey::Input(crate::PenInput::Pressure);
    let epoch = s.brush_settings.as_ref().unwrap().curve_epoch;
    let previews_before = s.engine.backend().live_preview_submits;
    s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key },
        action: crate::CurveEditorAction::Contact {
            epoch,
            phase: ContactPhase::Down,
            point: [50.0, 25.0],
            extent: [100.0, 100.0],
            pick_radius: None,
            contact: None,
        },
    })
    .unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key },
        action: crate::CurveEditorAction::Contact {
            epoch,
            phase: ContactPhase::Move,
            point: [50.0, 15.0],
            extent: [100.0, 100.0],
            pick_radius: None,
            contact: None,
        },
    })
    .unwrap();
    live_frame(&mut s, 200_000_000);
    assert!(s.engine.backend().live_preview_submits > previews_before);
    s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key },
        action: crate::CurveEditorAction::Contact {
            epoch,
            phase: ContactPhase::Cancel,
            point: [50.0, 15.0],
            extent: [100.0, 100.0],
            pick_radius: None,
            contact: None,
        },
    })
    .unwrap();
    assert!(!s.engine.live_edit_preview_active());

    let settles_before = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key },
        action: crate::CurveEditorAction::Contact {
            epoch,
            phase: ContactPhase::Down,
            point: [50.0, 25.0],
            extent: [100.0, 100.0],
            pick_radius: None,
            contact: None,
        },
    })
    .unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key },
        action: crate::CurveEditorAction::Contact {
            epoch,
            phase: ContactPhase::Up,
            point: [50.0, 20.0],
            extent: [100.0, 100.0],
            pick_radius: None,
            contact: None,
        },
    })
    .unwrap();
    live_frame(&mut s, 240_000_000);
    live_frame(&mut s, 260_000_000);
    assert!(s.engine.backend().live_settle_submits > settles_before);

    let panel = s
        .layout([1280.0, 800.0])
        .groups
        .iter()
        .flat_map(|g| g.panels.clone())
        .find(|p| p.kind() == PanelKind::Tiles)
        .expect("tiles panel exists");
    let tile = s
        .try_mutate_session(|m| {
            m.workspace
                .layout
                .insert_tools(panel, None, &[ToolbarControl::ColorPicker])?;
            Ok(*tile_ids(&m.workspace.layout, panel).last().unwrap())
        })
        .unwrap();
    let grab = BubbleGrab::Tile { panel, tile };
    let at = [640.0, 420.0];
    s.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag { grab, phase: ContactPhase::Down, position: at, viewport: [1280.0, 800.0], velocity: None, drop_under: crate::DropSurface::Canvas },
    })
    .unwrap();
    s.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag { grab, phase: ContactPhase::Up, position: at, viewport: [1280.0, 800.0], velocity: None, drop_under: crate::DropSurface::Canvas },
    })
    .unwrap();
    let (id, arc) = s
        .bubbles()
        .into_iter()
        .find_map(|b| {
            b.rings
                .iter()
                .find(|r| r.setting == "size")
                .map(|r| (b.id, r.arc))
        })
        .expect("Controls bubble mounts a size ring");
    let start = arc.point(0.3);
    let moved = arc.point(0.75);
    let before_val = s.engine.configured_brush().diameter;
    let settles_before_ring = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position: start, contact: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position: moved, contact: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Cancel, position: moved, contact: None } }).unwrap();
    live_frame(&mut s, 280_000_000);
    assert_eq!(s.engine.configured_brush().diameter, before_val);
    assert_eq!(s.engine.backend().live_settle_submits, settles_before_ring);

    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position: start, contact: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position: moved, contact: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Up, position: moved, contact: None } }).unwrap();
    live_frame(&mut s, 300_000_000);
    live_frame(&mut s, 320_000_000);
    assert!(s.engine.backend().live_settle_submits > settles_before_ring);
    assert_ne!(s.engine.live_edit_accepted_brush().unwrap().diameter, before_val);
}

#[test]
fn edit_last_stroke_pre_pub_off_change_and_phase2_scope() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.engine.backend_mut().hold_captures = true;
    let mut ts = 100_000_000u64;
    for (phase, pos) in [
        (PenPhase::Down, [160.0, 160.0]),
        (PenPhase::Move, [210.0, 175.0]),
        (PenPhase::Up, [260.0, 190.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    live_frame(&mut s, ts);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::PendingPublication);
    s.dispatch(UiAction::SetBrushSize { value: 75.0 }).unwrap();
    s.engine.backend_mut().hold_captures = false;
    live_frame(&mut s, 200_000_000);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let bar = s.state.brush_settings.as_ref().unwrap().edit_last_stroke.as_ref().unwrap();
    assert!(bar.status.as_deref().is_some_and(|msg| msg.starts_with("Not available for ")));

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    let bar = s.state.brush_settings.as_ref().unwrap().edit_last_stroke.as_ref().unwrap();
    assert!(bar.status.as_deref().is_some_and(|msg| msg.starts_with("Not available for ")));

    invoke(&mut s, CommandId::Airbrush);
    draw_live_stroke(&mut s, 300_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    draw_live_stroke(&mut s, 400_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    let settles_before = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 28.0 }).unwrap();
    live_frame(&mut s, 440_000_000);
    live_frame(&mut s, 460_000_000);
    assert!(s.engine.backend().live_settle_submits > settles_before);

    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::SetToolSetting {
        id: "second_mode".into(),
        value: f32::from(crate::tool_settings::SECOND_MODE_MASK),
    })
    .unwrap();
    draw_live_stroke(&mut s, 500_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    s.dispatch(UiAction::SetToolSetting {
        id: "second_mode".into(),
        value: f32::from(crate::tool_settings::SECOND_MODE_WASH),
    })
    .unwrap();
    live_frame(&mut s, 540_000_000);
    live_frame(&mut s, 560_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    assert_eq!(
        s.engine
            .live_edit_accepted_brush()
            .and_then(|b| b.second_brush.as_ref())
            .map(|st| st.join),
        Some(layer_core::SecondBrushJoin::Wash),
    );

    let layer_id = s.state.layers[0].id;
    s.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: layer_id, replace: false } }).unwrap();
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 600_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    let mask_settles_before = s.engine.backend().live_settle_submits;
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 44.0 }).unwrap();
    live_frame(&mut s, 640_000_000);
    live_frame(&mut s, 660_000_000);
    assert!(s.engine.backend().live_settle_submits > mask_settles_before);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    draw_live_stroke(&mut s, 700_000_000);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
    let bar = s.state.brush_settings.as_ref().unwrap().edit_last_stroke.as_ref().unwrap();
    assert!(bar.status.as_deref().is_some_and(|msg| msg.starts_with("Not available for ")));
}

#[test]
fn edit_last_stroke_refused_edit_keeps_accepted_brush_and_user_setting() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 100_000_000u64;
    for (phase, pos) in [
        (PenPhase::Down, [40.0, 40.0]),
        (PenPhase::Move, [340.0, 340.0]),
        (PenPhase::Move, [640.0, 640.0]),
        (PenPhase::Move, [900.0, 900.0]),
        (PenPhase::Up, [900.0, 900.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    live_frame(&mut s, ts);
    live_frame(&mut s, ts + 16_000_000);

    s.dispatch(UiAction::SetToolSetting { id: "count".into(), value: 16.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.01 }).unwrap();
    drain_live_settle(&mut s, 200_000_000);
    let accepted_before_refusal = s.engine.live_edit_accepted_brush().unwrap().clone();

    s.dispatch(UiAction::SetBrushSize { value: 1.0 }).unwrap();
    drain_live_settle(&mut s, 260_000_000);
    assert_eq!(s.engine.configured_brush().diameter, 1.0);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, accepted_before_refusal.diameter);

    let next_hardness = if (accepted_before_refusal.hardness - 0.35).abs() > 0.1 { 0.35 } else { 0.75 };
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: next_hardness }).unwrap();
    drain_live_settle(&mut s, 300_000_000);
    let accepted_next = s.engine.live_edit_accepted_brush().unwrap();
    assert!((accepted_next.hardness - next_hardness).abs() < 1e-4);
    assert_eq!(accepted_next.diameter, accepted_before_refusal.diameter);
}

#[test]
fn edit_last_stroke_reports_too_long_once_when_requested() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    let count = layer_engine::MAX_EDITABLE_POINTS + 1;
    let mut ts = 100_000u64;
    for i in 0..count {
        let phase = if i == 0 {
            PenPhase::Down
        } else if i + 1 == count {
            PenPhase::Up
        } else {
            PenPhase::Move
        };
        s.pen(PenEvent {
            device_id: 1,
            sequence: (i + 1) as u64,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: 40.0 + (i % 64) as f32, y: 64.0 },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 100_000;
        if (i + 1) % 200 == 0 || phase == PenPhase::Up {
            live_frame(&mut s, ts);
        }
    }
    for _ in 0..8 {
        ts += 25_000_000;
        live_frame(&mut s, ts);
        if !s.engine.has_active_stroke() {
            break;
        }
    }
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::TooLong);
    let expected = s.localization().text(MessageId::BRUSH_EDIT_LAST_STROKE_TOO_LONG).to_string();
    assert_ne!(s.state.notice.as_ref().map(|n| n.text.as_str()), Some(expected.as_str()));

    s.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
    let bar = s.state.brush_settings.as_ref().unwrap().edit_last_stroke.as_ref().unwrap();
    assert_eq!(bar.status.as_deref(), Some(expected.as_str()));
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.as_str()), Some(expected.as_str()));

    s.state.notice = None;
    live_frame(&mut s, ts + 16_000_000);
    assert_eq!(s.state.notice, None);
}

#[test]
fn edit_last_stroke_post_up_release_amends_new_queued_stroke_and_off_edit_invalidates_before_commit() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    let stroke1_rev = s
        .engine
        .document()
        .target_raster(s.engine.document().working.target.unwrap())
        .unwrap()
        .identity();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);

    let mut ts = 60_000_000u64;
    for (phase, pos) in [
        (PenPhase::Down, [160.0, 220.0]),
        (PenPhase::Move, [210.0, 235.0]),
        (PenPhase::Up, [260.0, 250.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    s.dispatch(UiAction::SetBrushSize { value: 42.0 }).unwrap();
    for _ in 0..4 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    assert_eq!(s.engine.undo_len(), 2);
    assert_eq!(s.engine.live_edit_accepted_brush().map(|b| b.diameter), Some(42.0));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    live_frame(&mut s, ts + 16_000_000);
    assert_eq!(
        s.engine
            .document()
            .target_raster(s.engine.document().working.target.unwrap())
            .unwrap()
            .identity(),
        stroke1_rev,
        "stroke 1 must remain untouched when a post-Up release follows queued stroke 2"
    );

    invoke(&mut s, CommandId::EditLastStroke);
    assert!(!s.command(CommandId::EditLastStroke).selected);
    let mut ts = 300_000_000u64;
    for (phase, pos) in [
        (PenPhase::Down, [160.0, 260.0]),
        (PenPhase::Move, [210.0, 275.0]),
        (PenPhase::Up, [260.0, 290.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    for _ in 0..4 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
}

#[test]
fn edit_last_stroke_preset_switch_and_off_edit_order_behind_accepted_settle() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    let stroke_rev_before = s
        .engine
        .document()
        .target_raster(s.engine.document().working.target.unwrap())
        .unwrap()
        .identity();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.command(CommandId::EditLastStroke).selected);

    s.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
    assert!(s.engine.live_edit_settle_pending());
    assert!(!s.can_park_document());
    assert!(s.park_document().is_err());
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    assert_eq!(
        s.state.brush.preset,
        DefaultBrushPreset::Paintbrush as u32,
        "preset switch must defer behind the accepted live settle"
    );
    let mut ts = 80_000_000u64;
    for _ in 0..4 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
    assert_ne!(
        s.engine
            .document()
            .target_raster(s.engine.document().working.target.unwrap())
            .unwrap()
            .identity(),
        stroke_rev_before,
        "accepted size settle must finish amending the stroke before preset switch detaches"
    );
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
    assert!(s.state.notice.is_none());
}

#[test]
fn edit_last_stroke_shared_pressure_curves_follow_saved_overrides_and_new_mappings() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    let own_pts = vec![[0.0, 0.0], [0.25, 0.85], [1.0, 1.0]];
    let shared_a = vec![[0.0, 0.0], [0.75, 0.2], [1.0, 1.0]];
    let shared_b = vec![[0.0, 0.0], [0.2, 0.9], [1.0, 1.0]];
    let own_curve = crate::brush_settings::compile_brush_curve(&own_pts);
    let shared_a_curve = crate::brush_settings::compile_brush_curve(&shared_a);
    let shared_b_curve = crate::brush_settings::compile_brush_curve(&shared_b);

    s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.7 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve {
            key: crate::BrushCurveKey::Setting("size@pressure"),
            points: own_pts.clone(),
        },
    })
    .unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SaveAsNew }).unwrap();
    let preset = s.state.brush.preset;
    assert!(s.tools.curves.get(&preset).is_none_or(|m| m.is_empty()));

    draw_live_stroke(&mut s, 10_000_000);
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 60_000_000u64;

    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve {
            key: crate::BrushCurveKey::Input(crate::PenInput::Pressure),
            points: shared_a.clone(),
        },
    })
    .unwrap();
    for _ in 0..3 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    let size_mapping = s
        .engine
        .live_edit_accepted_brush()
        .unwrap()
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Diameter, layer_core::BrushSensor::Pressure))
        .unwrap();
    assert_eq!(
        size_mapping.curve, own_curve,
        "editing shared pressure must not overwrite a saved own size curve"
    );

    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::UseSharedCurve {
            key: crate::BrushCurveKey::Setting("size@pressure"),
        },
    })
    .unwrap();
    for _ in 0..3 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve {
            key: crate::BrushCurveKey::Input(crate::PenInput::Pressure),
            points: shared_b.clone(),
        },
    })
    .unwrap();
    for _ in 0..3 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    let size_after_shared = s
        .engine
        .live_edit_accepted_brush()
        .unwrap()
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Diameter, layer_core::BrushSensor::Pressure))
        .unwrap();
    assert_eq!(
        size_after_shared.curve, shared_b_curve,
        "explicit UseShared must follow subsequent shared curve edits"
    );

    let gid = 0x02u64 << 56 | 7;
    s.dispatch(UiAction::ToolSettingContact {
        id: "opacity@pressure".into(),
        phase: ContactPhase::Down,
        value: Some(0.0),
        gesture_id: gid,
    })
    .unwrap();
    s.dispatch(UiAction::ToolSettingContact {
        id: "opacity@pressure".into(),
        phase: ContactPhase::Move,
        value: Some(0.6),
        gesture_id: gid,
    })
    .unwrap();
    let preview_opacity = s
        .engine
        .configured_brush()
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Opacity, layer_core::BrushSensor::Pressure))
        .unwrap();
    assert_eq!(
        preview_opacity.curve, shared_b_curve,
        "newly enabled mapping during preview must resolve the active shared curve"
    );
    s.dispatch(UiAction::ToolSettingContact {
        id: "opacity@pressure".into(),
        phase: ContactPhase::Up,
        value: Some(0.6),
        gesture_id: gid,
    })
    .unwrap();
    for _ in 0..3 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    let settled_opacity = s
        .engine
        .live_edit_accepted_brush()
        .unwrap()
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Opacity, layer_core::BrushSensor::Pressure))
        .unwrap();
    assert_eq!(settled_opacity.curve, shared_b_curve);
    assert_ne!(settled_opacity.curve, shared_a_curve);
}

#[test]
fn edit_last_stroke_phone_and_toolbar_cancel_stream_commits_no_settle() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    s.set_viewport([390., 844.], [390, 844]).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 60_000_000u64;
    live_frame(&mut s, ts);

    let origin = s.engine.configured_brush().diameter;
    let checkpoint_before = s.engine.checkpoint();
    let settles_before = s.engine.backend().live_settle_submits;
    let rail_ref = s.test_controls().resolve_phone_slider(0).unwrap().edit;
    let cid = UiSession::<Recorder>::test_contact_id(11);

    s.dispatch(ControlInput::down(rail_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, origin)))
        .unwrap();
    s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 64.0)))
        .unwrap();
    ts += 16_000_000;
    live_frame(&mut s, ts);
    s.dispatch(ControlInput::cancel(cid))
        .unwrap();
    for _ in 0..3 {
        ts += 16_000_000;
        live_frame(&mut s, ts);
    }
    assert_eq!(s.engine.backend().live_settle_submits, settles_before);
    assert!(!s.engine.live_edit_settle_pending());
    assert_eq!(s.engine.checkpoint(), checkpoint_before);
    assert_eq!(s.engine.configured_brush().diameter, origin);
}

#[test]
fn edit_last_stroke_cancelled_and_stale_gestures_cannot_mutate_or_cancel_active_drag() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    invoke(&mut s, CommandId::EditLastStroke);
    let origin = s.engine.configured_brush().diameter;
    let gid1 = 0x02u64 << 56 | 1;

    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Down,
        value: Some(origin),
        gesture_id: gid1,
    })
    .unwrap();
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Move,
        value: Some(55.0),
        gesture_id: gid1,
    })
    .unwrap();
    assert_eq!(s.engine.configured_brush().diameter, 55.0);

    s.pen(PenEvent {
        device_id: 1,
        sequence: 100,
        timestamp_ns: 100_000_000,
        view_revision: s.state.camera.revision,
        surface_position: Point { x: 160.0, y: 160.0 },
        pressure: 0.75,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase: PenPhase::Down,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    assert_eq!(s.engine.configured_brush().diameter, 55.0, "a stroke that starts drops the slider where it is");
    drain_live_settle(&mut s, 101_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().map(|b| b.diameter), Some(55.0));

    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Up,
        value: Some(70.0),
        gesture_id: gid1,
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        55.0,
        "a late Up from a dropped slider must not become a discrete edit"
    );

    for (seq, phase, x) in [(201, PenPhase::Move, 210.0), (202, PenPhase::Up, 240.0)] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: seq * 1_000_000,
            view_revision: s.state.camera.revision,
            surface_position: Point { x, y: 160.0 },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
    }
    live_frame(&mut s, 220_000_000);
    live_frame(&mut s, 240_000_000);

    let gid2 = 0x02u64 << 56 | 2;
    let stale_other = 0x03u64 << 56 | 9;
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Down,
        value: Some(origin),
        gesture_id: gid2,
    })
    .unwrap();
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Move,
        value: Some(44.0),
        gesture_id: gid2,
    })
    .unwrap();
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Cancel,
        value: Some(origin),
        gesture_id: stale_other,
    })
    .unwrap();
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Cancel,
        value: Some(origin),
        gesture_id: 0,
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        44.0,
        "stale nonzero or legacy-zero Cancel must not cancel an active drag"
    );
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Up,
        value: Some(44.0),
        gesture_id: gid2,
    })
    .unwrap();
    live_frame(&mut s, 260_000_000);
    live_frame(&mut s, 280_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().map(|b| b.diameter), Some(44.0));
}

#[test]
fn edit_last_stroke_curve_drag_cancels_on_back_to_library_and_drops_on_pen_down() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.7 }).unwrap();
    draw_live_stroke(&mut s, 10_000_000);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let committed_mappings = s.engine.configured_brush().mappings.clone();
    let key = crate::BrushCurveKey::Input(crate::PenInput::Pressure);

    let start_drag = |s: &mut UiSession<Recorder>| {
        let epoch = s.brush_settings.as_ref().unwrap().curve_epoch;
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::BrushInput { key },
            action: CurveEditorAction::Contact {
                epoch,
                phase: ContactPhase::Down,
                point: [100.0, 100.0],
                extent: [200.0, 200.0],
                pick_radius: None,
                contact: None,
            },
        })
        .unwrap();
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::BrushInput { key },
            action: CurveEditorAction::Contact {
                epoch,
                phase: ContactPhase::Move,
                point: [40.0, 20.0],
                extent: [200.0, 200.0],
                pick_radius: None,
                contact: None,
            },
        })
        .unwrap();
    };

    start_drag(&mut s);
    assert_ne!(s.engine.configured_brush().mappings, committed_mappings);
    assert!(s.engine.live_edit_preview_active());

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::BackToLibrary,
    })
    .unwrap();
    assert!(s.brush_settings.as_ref().unwrap().curve_drag.is_none());
    assert!(!s.engine.live_edit_preview_active());
    assert_eq!(
        s.engine.configured_brush().mappings,
        committed_mappings,
        "BackToLibrary must cancel curve preview and restore committed mappings"
    );

    let preset = s.state.brush.preset;
    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::OpenBrush { id: preset },
    })
    .unwrap();
    assert!(s.command(CommandId::EditLastStroke).selected);
    start_drag(&mut s);
    assert_ne!(s.engine.configured_brush().mappings, committed_mappings);
    assert!(s.engine.live_edit_preview_active());

    s.pen(PenEvent {
        device_id: 1,
        sequence: 200,
        timestamp_ns: 200_000_000,
        view_revision: s.state.camera.revision,
        surface_position: Point { x: 160.0, y: 160.0 },
        pressure: 0.75,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase: PenPhase::Down,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    });
    assert!(s.brush_settings.as_ref().unwrap().curve_drag.is_none());
    assert!(!s.engine.live_edit_preview_active());
    let dropped_mappings = s.engine.configured_brush().mappings.clone();
    assert_ne!(dropped_mappings, committed_mappings, "a stroke that starts drops the curve point where it is");
    drain_live_settle(&mut s, 201_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().map(|b| b.mappings.clone()), Some(dropped_mappings));
}

#[test]
fn edit_last_stroke_brush_undo_after_refusal_and_reset_setting_atomic_release() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 10_000_000u64;
    for (phase, pos) in [
        (PenPhase::Down, [40.0, 40.0]),
        (PenPhase::Move, [340.0, 340.0]),
        (PenPhase::Move, [640.0, 640.0]),
        (PenPhase::Move, [900.0, 900.0]),
        (PenPhase::Up, [900.0, 900.0]),
    ] {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        });
        ts += 10_000_000;
    }
    live_frame(&mut s, ts);
    live_frame(&mut s, ts + 16_000_000);

    s.dispatch(UiAction::SetToolSetting { id: "count".into(), value: 16.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.01 }).unwrap();
    drain_live_settle(&mut s, 200_000_000);
    let accepted_before = s.engine.live_edit_accepted_brush().unwrap().clone();

    s.dispatch(UiAction::SetBrushSize { value: 1.0 }).unwrap();
    drain_live_settle(&mut s, 260_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, accepted_before.diameter);

    let orig_hardness = accepted_before.hardness;
    let next_hardness = if (orig_hardness - 0.35).abs() > 0.1 { 0.35 } else { 0.75 };
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: next_hardness }).unwrap();
    drain_live_settle(&mut s, 300_000_000);
    assert!((s.engine.live_edit_accepted_brush().unwrap().hardness - next_hardness).abs() < 1e-4);

    s.state.notice = None;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    drain_live_settle(&mut s, 340_000_000);
    let after_undo = s.engine.live_edit_accepted_brush().unwrap();
    assert!(
        (after_undo.hardness - orig_hardness).abs() < 1e-4,
        "Brush Undo of hardness must apply without retrying refused 1 px size"
    );
    assert_eq!(after_undo.diameter, accepted_before.diameter);
    assert!(s.state.notice.is_none());

    let mut s2 = session(Platform::Gtk);
    select_dry_paintbrush(&mut s2);
    s2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let default_sp = crate::tool_settings::value(s2.engine.configured_brush(), "size@pressure").unwrap_or(0.0);
    let custom_sp = if (default_sp - 0.8).abs() > 0.1 { 0.8 } else { 0.3 };
    let custom_pts = vec![[0.0, 0.0], [0.2, 0.9], [1.0, 1.0]];
    s2.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: custom_sp }).unwrap();
    s2.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve {
            key: crate::BrushCurveKey::Setting("size@pressure"),
            points: custom_pts,
        },
    })
    .unwrap();
    draw_live_stroke(&mut s2, 10_000_000);
    invoke(&mut s2, CommandId::EditLastStroke);
    for i in 0..(layer_engine::MAX_ACCEPTED_SETTLES - 1) {
        s2.dispatch(UiAction::SetBrushSize { value: 20.0 + i as f32 }).unwrap();
    }
    s2.state.notice = None;
    s2.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::ResetSetting { id: "size@pressure".into() },
    })
    .unwrap();
    let mut t2 = 80_000_000u64;
    for _ in 0..20 {
        t2 += 16_000_000;
        live_frame(&mut s2, t2);
    }
    assert!(s2.state.notice.is_none(), "ResetSetting must consume one FIFO slot atomically");
    let accepted2 = s2.engine.live_edit_accepted_brush().unwrap();
    let expected_sp = crate::tool_settings::value(s2.engine.configured_brush(), "size@pressure");
    assert_eq!(crate::tool_settings::value(accepted2, "size@pressure"), expected_sp);
    let expected_curve = s2
        .engine
        .configured_brush()
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Diameter, layer_core::BrushSensor::Pressure))
        .map(|m| m.curve);
    let accepted_curve = accepted2
        .mappings
        .iter()
        .find(|m| (m.target, m.sensor) == (layer_core::BrushTarget::Diameter, layer_core::BrushSensor::Pressure))
        .map(|m| m.curve);
    assert_eq!(accepted_curve, expected_curve);
}

#[test]
fn edit_last_stroke_invalidates_on_reset_all_brushes_reload_and_backup_restore() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    let orig_hardness = s.engine.configured_brush().hardness;
    let alt_hardness = if (orig_hardness - 0.25).abs() > 0.1 { 0.25 } else { 0.85 };
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: alt_hardness }).unwrap();
    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    s.reset_brushes().unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(
        s.engine.live_edit_status(),
        layer_engine::LiveEditStatus::NoStroke,
        "ResetAllBrushes must detach the live stroke even when the preset ID stays the same"
    );

    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    let mut reloaded_tools = s.tools.snapshot();
    let preset = s.state.brush.preset;
    let loc = s.localization().clone();
    reloaded_tools.set_override(preset, "hardness", alt_hardness, &loc).unwrap();
    let slots = s.state.tool_slots.clone();
    s.apply_tools_reload(reloaded_tools, slots).unwrap();
    assert_eq!(
        s.engine.live_edit_status(),
        layer_engine::LiveEditStatus::NoStroke,
        "external reload changing active brush under the same preset ID must detach the live stroke"
    );

    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    let mut restored_tools = s.tools.snapshot();
    let loc = s.localization().clone();
    restored_tools.set_override(preset, "hardness", alt_hardness, &loc).unwrap();
    let slots = s.state.tool_slots.clone();
    let receipt = crate::brush_library::BrushLibraryReceipt {
        changed: true,
        label: "Restore".into(),
        target_brush: Some(preset),
        target_set: None,
        patch: crate::brush_library::BrushHistoryPatch::default(),
        slot_changes: Vec::new(),
        effect: crate::brush_library::BrushOpEffect::RestoredBackup {
            notice: "Restored".into(),
        },
    };
    s.apply_accepted_brush_op(Some(restored_tools), Some(slots), receipt).unwrap();
    assert_eq!(
        s.engine.live_edit_status(),
        layer_engine::LiveEditStatus::NoStroke,
        "backup restore keeping the same preset ID must detach the live stroke"
    );
}

#[test]
fn edit_last_stroke_refused_settle_does_not_trap_preset_selection() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    let size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(1);
    s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, s.engine.configured_brush().diameter)))
        .unwrap();
    s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 64.0)))
        .unwrap();
    assert!(s.engine.live_edit_settle_pending());
    s.engine.backend_mut().refuse_memory = true;
    live_frame(&mut s, 100_000_000);
    s.engine.backend_mut().refuse_memory = false;

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    live_frame(&mut s, 116_000_000);
    assert_eq!(
        s.state.brush.preset,
        DefaultBrushPreset::Pencil as u32,
        "SelectBrush must not stay trapped behind a refused live settle"
    );
    assert!(!s.engine.live_edit_settle_pending());
}

#[test]
fn edit_last_stroke_menu_duplicate_and_off_texture_or_type_wait_for_pending_release() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    let paint_id = s.state.brush.preset;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 10_000_000);

    s.engine.backend_mut().hold_captures = true;
    s.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
    assert!(s.engine.live_edit_settle_pending());
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu {
            id: DefaultBrushPreset::Pencil as u32,
            action: crate::BrushMenuAction::Duplicate,
        },
    })
    .unwrap();
    assert_eq!(
        s.state.brush.preset, paint_id,
        "Menu-wrapped Duplicate on another brush must wait behind a pending live release"
    );
    assert!(s.engine.live_edit_settle_pending());
    s.engine.backend_mut().hold_captures = false;
    live_frame(&mut s, 100_000_000);
    live_frame(&mut s, 116_000_000);
    assert_ne!(s.state.brush.preset, paint_id);

    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 200_000_000);
    s.engine.backend_mut().hold_captures = true;
    s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
    assert!(s.engine.live_edit_settle_pending());
    invoke(&mut s, CommandId::EditLastStroke);
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: None },
    })
    .unwrap();
    assert!(
        s.engine.live_edit_settle_pending(),
        "SelectTextureImage while OFF must wait behind a pending live release"
    );
    s.engine.backend_mut().hold_captures = false;
    live_frame(&mut s, 300_000_000);
    live_frame(&mut s, 316_000_000);
    live_frame(&mut s, 332_000_000);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);

    invoke(&mut s, CommandId::EditLastStroke);
    draw_live_stroke(&mut s, 400_000_000);
    s.engine.backend_mut().hold_captures = true;
    s.dispatch(UiAction::SetBrushSize { value: 80.0 }).unwrap();
    assert!(s.engine.live_edit_settle_pending());
    invoke(&mut s, CommandId::EditLastStroke);
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetType { brush_type: crate::BrushType::DryMedia },
    })
    .unwrap();
    assert!(
        s.engine.live_edit_settle_pending(),
        "SetType while OFF must wait behind a pending live release"
    );
    s.engine.backend_mut().hold_captures = false;
    live_frame(&mut s, 500_000_000);
    live_frame(&mut s, 516_000_000);
    live_frame(&mut s, 532_000_000);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke);
}

#[test]
fn edit_last_stroke_stale_paired_cancel_stale_context_and_disabled_up_do_not_clobber() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    s.set_viewport([390., 844.], [390, 844]).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 60_000_000u64;
    live_frame(&mut s, ts);

    let origin = s.engine.configured_brush().diameter;
    let rail_ref = s.test_controls().resolve_phone_slider(0).unwrap().edit;
    let cid_a = UiSession::<Recorder>::test_contact_id(21);
    let cid_b = UiSession::<Recorder>::test_contact_id(22);

    s.dispatch(ControlInput::down(rail_ref, cid_b, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, origin)))
        .unwrap();
    s.dispatch(ControlInput::moved(cid_b, test_setting_action("size", ContactPhase::Move, 72.0)))
        .unwrap();
    ts += 16_000_000;
    live_frame(&mut s, ts);

    s.dispatch(ControlInput::cancel(cid_a))
        .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        72.0,
        "stale drag A's Cancel must not kill active drag B"
    );
    assert!(
        s.state.phone.slider.is_some(),
        "stale drag A's Cancel must not clear active drag B's phone slider capture"
    );

    let stale_ref = ControlRef { revision: rail_ref.revision.wrapping_add(1), ..rail_ref };
    s.dispatch(ControlInput::down(stale_ref, cid_a, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, origin)))
        .unwrap();
    s.dispatch(ControlInput::cancel(cid_a))
        .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        72.0,
        "a stale control Down or Cancel must not kill active drag B"
    );

    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(s.engine.configured_brush().diameter, origin);
    s.dispatch(ControlInput::up(cid_b, test_setting_action("size", ContactPhase::Up, 72.0)))
        .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        origin,
        "disabling Edit last stroke mid-drag must reject that drag's late Up even while OFF"
    );
}

#[test]
fn edit_last_stroke_redo_of_reset_all_restores_round_tip_over_image_tip() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);

    let orig_hardness = s.engine.configured_brush().hardness;
    let alt_hardness = if (orig_hardness - 0.35).abs() > 0.1 { 0.35 } else { 0.75 };
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: alt_hardness }).unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetTipShape {
            target: crate::TipTarget::Primary,
            shape: crate::BrushTipShape::Image,
        },
    })
    .unwrap();
    assert!(matches!(s.engine.configured_brush().tip, layer_core::BrushTip::Mask(_)));

    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(
        s.engine.live_edit_accepted_brush().unwrap().tip,
        layer_core::BrushTip::Mask(_)
    ));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    live_frame(&mut s, 100_000_000);
    live_frame(&mut s, 116_000_000);
    assert_eq!(
        s.engine.live_edit_accepted_brush().unwrap().tip,
        layer_core::BrushTip::AnalyticEllipse
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    live_frame(&mut s, 140_000_000);
    live_frame(&mut s, 156_000_000);
    assert!(matches!(
        s.engine.live_edit_accepted_brush().unwrap().tip,
        layer_core::BrushTip::Mask(_)
    ));

    s.state.notice = None;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    live_frame(&mut s, 180_000_000);
    live_frame(&mut s, 196_000_000);
    assert_eq!(
        s.engine.live_edit_accepted_brush().unwrap().tip,
        layer_core::BrushTip::AnalyticEllipse,
        "Redo of Reset All must swap back to round tip instead of failing hardness validation on the masked accepted brush"
    );
    assert!(s.state.notice.is_none());
}

#[test]
fn edit_last_stroke_focus_refresh_invalidates_changed_same_preset_hardness() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    let preset = s.state.brush.preset;
    draw_live_stroke(&mut s, 10_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    let mut external = s.editing_state();
    let loc = s.state.localization.clone();
    let alt_hardness = if (s.engine.configured_brush().hardness - 0.3).abs() > 0.1 { 0.3 } else { 0.8 };
    external.tools.set_override(preset, "hardness", alt_hardness, &loc).unwrap();
    s.apply_external_editing_state(external).unwrap();

    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(
        s.engine.live_edit_status(),
        layer_engine::LiveEditStatus::NoStroke,
        "focus refresh that changes hardness on the active preset must invalidate the live stroke"
    );
}

#[test]
fn edit_last_stroke_works_for_wet_and_smudge_stamp_brushes() {
    for (preset, strength_id, strength_value) in [
        (DefaultBrushPreset::HogFlat, "flow", 0.35),
        (DefaultBrushPreset::PaintingKnife, "flow", 0.4),
        (DefaultBrushPreset::TexturedSmear, "pull", 0.72),
    ] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        draw_live_stroke(&mut s, 10_000_000);
        assert!(
            matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }),
            "{preset:?}: must be Ready"
        );
        let original_color = s.engine.live_edit_accepted_brush().unwrap().color_rgba_linear;

        invoke(&mut s, CommandId::EditLastStroke);
        let bar = s
            .state
            .brush_settings
            .as_ref()
            .and_then(|v| v.edit_last_stroke.as_ref())
            .expect("edit_last_stroke toggle bar");
        assert!(bar.active && bar.status.is_none(), "{preset:?}: expected active bar without unavailable status, got {bar:?}");

        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.9, 0.2, 1.0] }).unwrap();
        for (gesture_id, id, value) in [(1u64, "size", 160.0), (2u64, strength_id, strength_value)] {
            let source = test_setting_ref(&mut s, ControlSurface::Toolbar, id);
            let cid = UiSession::<Recorder>::test_contact_id(gesture_id);
            s.dispatch(ControlInput::down(source, cid, s.state.phone.turn_generation, test_setting_action(id, ContactPhase::Down, value)))
                .unwrap();
            s.dispatch(ControlInput::moved(cid, test_setting_action(id, ContactPhase::Move, value)))
                .unwrap();
            let mut ts = 100_000_000 + gesture_id * 100_000_000;
            for _ in 0..32 {
                live_frame(&mut s, ts);
                ts += 16_000_000;
                if !s.engine.live_edit_work_pending() {
                    break;
                }
            }
            assert!(s.engine.backend().live_preview_submits > 0, "{preset:?} {id}: preview submitted");
            s.dispatch(ControlInput::up(cid, test_setting_action(id, ContactPhase::Up, value)))
                .unwrap();
            for _ in 0..32 {
                live_frame(&mut s, ts);
                ts += 16_000_000;
                if !s.engine.live_edit_settle_pending() && !s.engine.live_edit_work_pending() {
                    break;
                }
            }
            assert!(!s.engine.live_edit_settle_pending(), "{preset:?} {id}: settled");
        }
        assert_eq!(s.engine.live_edit_accepted_brush().unwrap().diameter, 160.0);
        assert_eq!(
            s.engine.live_edit_accepted_brush().unwrap().color_rgba_linear,
            original_color,
            "{preset:?}: live edit keeps original stroke color"
        );

        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke, "{preset:?}: switching brush ends stroke");
    }
}

#[test]
fn edit_last_stroke_second_quick_release_settles_after_the_first_without_other_input() {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TILE_SIZE, TileBlob, TileKey};
    let release = |s: &mut UiSession<Recorder>, value: f32, gesture_id: u64| {
        let source = test_setting_ref(s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(gesture_id);
        s.dispatch(ControlInput::down(source, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, value))).unwrap();
        s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, value))).unwrap();
    };
    for platform in [Platform::Gtk, Platform::Web] {
        for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::HogFlat] {
            let label = format!("{platform:?} {preset:?}");
            let mut s = session(platform);
            s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
            draw_live_stroke(&mut s, 1_000_000_000);
            invoke(&mut s, CommandId::EditLastStroke);
            s.engine.backend_mut().hold_captures = true;
            release(&mut s, 48.0, 7);
            let mut now = 1_100_000_000;
            for _ in 0..16 {
                if !s.engine.backend().held_publications.is_empty() { break; }
                pump_live_dabs(&mut s, now);
                s.frame(now, now).unwrap();
                now += 16_000_000;
            }
            assert_eq!(s.engine.backend().held_publications.len(), 1, "{label}: settle A is held");
            release(&mut s, 72.0, 8);

            let (_, publication) = s.engine.backend_mut().held_publications.pop().unwrap();
            let descriptor = RasterPlane::Color.descriptor(s.engine.document().composition().color);
            let mut data = RasterData::default();
            data.tiles.insert(
                TileKey { plane: RasterPlane::Color, coordinate: [0, 0] },
                RasterTile::backed(TileBlob::encode(descriptor, &vec![128; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap()),
            );
            publication.publish(Ok(data)).unwrap();
            s.engine.backend_mut().hold_captures = false;
            pump_live_dabs(&mut s, now);
            let _ = s.frame_demand();
            s.frame(now, now).unwrap();
            assert!(s.engine.live_edit_settle_pending(), "{label}: settle B is still to run");
            for _ in 0..8 {
                if !s.engine.live_edit_settle_pending() { break; }
                now += 16_000_000;
                pump_live_dabs(&mut s, now);
                s.frame(now, now).unwrap();
            }
            assert!(!s.engine.live_edit_settle_pending(), "{label}: settle B finishes without other input");
        }
    }
}

#[test]
fn edit_last_stroke_picture_color_toggle_and_gray_texture_swap_match_fresh_paint() {
    use crate::{BrushSettingsAction as A, PictureColorTarget, TipTarget};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::recipe::table::Value;
    use layer_core::recipe::{
        Effect, Engine, How, Input, Part, Picture, PictureColor, Recipe, Response, Rule, Shape,
        Texture, Tip, TipImage, TipOrder, Tool as RecipeTool, When,
    };
    use layer_core::tip_masks::{PictureKind, TipPicture};
    use layer_core::{Edit, Rect, Selection};

    let rgba_pic = TipPicture { kind: PictureKind::Rgba, width: 4, height: 4, pixels: [220, 40, 20, 255].repeat(16) };
    let two_ink_pic = TipPicture { kind: PictureKind::GrayAlpha, width: 4, height: 4, pixels: [200, 255].repeat(16) };
    let (rgba_id, two_ink_id) = (rgba_pic.identity(), two_ink_pic.identity());
    let primary_ink = RgbColor::new(RgbSpace::Srgb, [0.1, 0.25, 0.9, 1.0]).unwrap();
    let panel_bg = RgbColor::new(RgbSpace::Srgb, [0.15, 0.85, 0.2, 1.0]).unwrap();
    let sel_rect = Rect { min: Point { x: 140.0, y: 140.0 }, max: Point { x: 320.0, y: 240.0 } };
    let selection = Selection::polygon(sel_rect.corners().to_vec()).unwrap();

    let setup_session = |recipe: Option<&Recipe>, bg: RgbColor, with_selection: bool| -> UiSession<Recorder> {
        let mut s = session(Platform::Gtk);
        s.tip_picture_loaded(&rgba_id, PictureKind::Rgba, 4, 4, rgba_pic.pixels.clone().into()).unwrap();
        s.tip_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.clone().into()).unwrap();
        s.texture_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.clone().into()).unwrap();
        s.state.colors.background = bg;
        s.dispatch(UiAction::SetColor { rgba: primary_ink.encoded_in(RgbSpace::Srgb).unwrap() }).unwrap();
        if with_selection {
            let mut working = s.engine.document().working.clone();
            working.selection = Some(selection.clone());
            s.layer_edit(Edit::Working(working)).unwrap();
        }
        if let Some(recipe) = recipe {
            let own_id = crate::tools::OWN_BRUSH_FIRST;
            let saved = layer_core::recipe::SavedRecipe::try_from(recipe).unwrap();
            let own = crate::tools::OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, recipe.name.clone(), saved);
            s.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
            s.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
        } else {
            select_dry_paintbrush(&mut s);
        }
        s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
        s
    };

    let fresh_paint_with_seed = |template: &UiSession<Recorder>, recipe: Option<&Recipe>, bg: RgbColor, with_selection: bool, seed: layer_core::StrokeId| {
        let mut fresh = setup_session(recipe, bg, with_selection);
        let brush = template.engine.configured_brush().clone();
        fresh.engine.set_brush(brush).unwrap();
        while fresh.engine.document().next_stroke_id() < seed {
            let _ = fresh.engine.allocate_stroke_id();
        }
        assert_eq!(fresh.engine.document().next_stroke_id(), seed);
        fresh.engine.backend_mut().canvas_batches.clear();
        draw_live_stroke(&mut fresh, 10_000_000);
        let (_, style, dabs) = fresh.engine.backend().canvas_batches.last().cloned().expect("fresh batch");
        (style, dabs)
    };
    let normalize_style = |mut style: layer_render::DabStyle, stroke_id: layer_core::StrokeId, uses_second_color: bool| {
        style.grain_seed = Some(style.grain_seed.unwrap_or(stroke_id.0));
        if !uses_second_color {
            style.second_color = [0.0; 3];
        }
        style
    };
    let assert_settled_matches_fresh = |s: &UiSession<Recorder>, recipe: Option<&Recipe>, bg: RgbColor, with_selection: bool, seed: layer_core::StrokeId, label: &str| {
        let (settled_id, settled_style, settled_dabs) = s.engine.backend().canvas_batches.last().cloned().expect("settled batch");
        assert_eq!(settled_style.grain_seed, Some(seed.0), "{label}: live edit must preserve seed stroke id");
        let (fresh_style, fresh_dabs) = fresh_paint_with_seed(s, recipe, bg, with_selection, seed);
        let uses_second = s.engine.configured_brush().uses_second_color();
        assert_eq!(
            normalize_style(settled_style, settled_id, uses_second),
            normalize_style(fresh_style, seed, uses_second),
            "{label}: DabStyle must match fresh paint"
        );
        assert_eq!(settled_dabs, fresh_dabs, "{label}: dabs must match fresh paint");
    };

    let tip_recipe = Recipe {
        id: "223344556677889900aabbccddeeff11".into(),
        name: "Live Colored Tip".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: Default::default(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip {
                shape: Shape::Images,
                order: Some(TipOrder::Random),
                images: vec![
                    TipImage {
                        id: "s-rgba".into(),
                        image: rgba_id.clone(),
                        color: Some(PictureColor::Picture),
                        when: When::new(),
                        weight: Some(2.0),
                        rules: vec![Rule {
                            id: "r1".into(),
                            target: "size",
                            how: How::Multiply,
                            effect: Effect::Driven(Response { by: Input::Pressure, range: [0.0, 1.0], curve: None }, [0.5, 1.0]),
                            when: When::new(),
                            scale: None,
                        }],
                    },
                    TipImage {
                        id: "s-ink".into(),
                        image: two_ink_id.clone(),
                        color: Some(PictureColor::SecondColor),
                        when: When::new(),
                        weight: Some(3.0),
                        rules: Vec::new(),
                    },
                ],
                second_color: None,
            },
            texture: None,
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };

    let mut s = setup_session(Some(&tip_recipe), panel_bg, true);
    draw_live_stroke(&mut s, 10_000_000);
    let seed = s.engine.backend().canvas_batches.last().unwrap().0;
    invoke(&mut s, CommandId::EditLastStroke);

    s.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Tip, enabled: false } }).unwrap();
    drain_live_settle(&mut s, 100_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().tip_colors.as_ref(), &[Some(PictureColor::Main), Some(PictureColor::Main)]);
    assert_settled_matches_fresh(&s, Some(&tip_recipe), panel_bg, true, seed, "tip colors off");

    s.dispatch(UiAction::BrushSettings { action: A::Undo }).unwrap();
    drain_live_settle(&mut s, 200_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().tip_colors.as_ref(), &[Some(PictureColor::Picture), Some(PictureColor::SecondColor)]);
    assert_settled_matches_fresh(&s, Some(&tip_recipe), panel_bg, true, seed, "tip colors undo");

    s.dispatch(UiAction::BrushSettings { action: A::Redo }).unwrap();
    drain_live_settle(&mut s, 300_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().unwrap().tip_colors.as_ref(), &[Some(PictureColor::Main), Some(PictureColor::Main)]);
    assert_settled_matches_fresh(&s, Some(&tip_recipe), panel_bg, true, seed, "tip colors redo");

    let ribbon_recipe = Recipe {
        id: "3344556677889900aabbccddeeff1122".into(),
        name: "Live Two-Ink Ribbon".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: [("grain_placement", Value::Word("follows_stroke"))].into_iter().collect(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
            texture: Some(Texture {
                id: "strip".into(),
                picture: Picture::Image(two_ink_id.clone()),
                color: Some(PictureColor::Main),
            }),
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };

    let mut s_rib = setup_session(Some(&ribbon_recipe), panel_bg, false);
    draw_live_stroke(&mut s_rib, 10_000_000);
    let rib_seed = s_rib.engine.backend().canvas_batches.last().unwrap().0;
    invoke(&mut s_rib, CommandId::EditLastStroke);

    s_rib.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Texture, enabled: true } }).unwrap();
    drain_live_settle(&mut s_rib, 100_000_000);
    assert_eq!(s_rib.engine.live_edit_accepted_brush().unwrap().grain.as_ref().unwrap().color, Some(PictureColor::SecondColor));
    assert_eq!(
        s_rib.engine.live_edit_accepted_brush().unwrap().color_dynamics.secondary_color_rgba_linear,
        panel_bg.linear_in(RgbSpace::Srgb).unwrap(),
    );
    assert_settled_matches_fresh(&s_rib, Some(&ribbon_recipe), panel_bg, false, rib_seed, "ribbon colors on");

    s_rib.dispatch(UiAction::BrushSettings { action: A::Undo }).unwrap();
    drain_live_settle(&mut s_rib, 200_000_000);
    assert_eq!(s_rib.engine.live_edit_accepted_brush().unwrap().grain.as_ref().unwrap().color, Some(PictureColor::Main));
    assert_settled_matches_fresh(&s_rib, Some(&ribbon_recipe), panel_bg, false, rib_seed, "ribbon colors undo");

    let mut s_gray = setup_session(None, panel_bg, false);
    draw_live_stroke(&mut s_gray, 10_000_000);
    let gray_seed = s_gray.engine.backend().canvas_batches.last().unwrap().0;
    invoke(&mut s_gray, CommandId::EditLastStroke);

    let linen = layer_core::paper::paper_asset_id("linen");
    s_gray.dispatch(UiAction::BrushSettings { action: A::SelectTextureImage { target: TipTarget::Primary, asset: Some(linen.clone()) } }).unwrap();
    drain_live_settle(&mut s_gray, 100_000_000);
    assert_eq!(s_gray.engine.live_edit_accepted_brush().unwrap().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()), Some(linen.as_str()));
    assert_settled_matches_fresh(&s_gray, None, panel_bg, false, gray_seed, "gray texture swap");

    s_gray.dispatch(UiAction::BrushSettings { action: A::ClearTexture { target: TipTarget::Primary } }).unwrap();
    drain_live_settle(&mut s_gray, 200_000_000);
    assert!(s_gray.engine.live_edit_accepted_brush().unwrap().grain.is_none());
    assert_settled_matches_fresh(&s_gray, None, panel_bg, false, gray_seed, "gray texture clear");

    s_gray.dispatch(UiAction::BrushSettings { action: A::Undo }).unwrap();
    drain_live_settle(&mut s_gray, 300_000_000);
    assert_eq!(s_gray.engine.live_edit_accepted_brush().unwrap().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()), Some(linen.as_str()));
    assert_settled_matches_fresh(&s_gray, None, panel_bg, false, gray_seed, "gray texture undo clear");

    s_gray.dispatch(UiAction::BrushSettings { action: A::Redo }).unwrap();
    drain_live_settle(&mut s_gray, 400_000_000);
    assert!(s_gray.engine.live_edit_accepted_brush().unwrap().grain.is_none());
    assert_settled_matches_fresh(&s_gray, None, panel_bg, false, gray_seed, "gray texture redo clear");
}

#[test]
fn edit_last_stroke_tool_and_brush_choice_finishes_held_size_while_refused_choice_keeps_it() {
    let setup = || {
        let mut s = session(Platform::Gtk);
        select_dry_paintbrush(&mut s);
        s.dispatch(UiAction::SetBrushSize { value: 92.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        draw_live_stroke(&mut s, 10_000_000);
        s
    };
    for choice in [CommandId::Pencil, CommandId::Crop] {
        let mut explicit = setup();
        let exp_ref = test_setting_ref(&mut explicit, ControlSurface::Toolbar, "size");
        let exp_cid = UiSession::<Recorder>::test_contact_id(809);
        explicit.dispatch(ControlInput::down(exp_ref, exp_cid, explicit.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 92.0))).unwrap();
        explicit.dispatch(ControlInput::moved(exp_cid, test_setting_action("size", ContactPhase::Move, 42.0))).unwrap();
        live_frame(&mut explicit, 120_000_000);
        explicit.dispatch(ControlInput::up(exp_cid, test_setting_action("size", ContactPhase::Up, 42.0))).unwrap();
        drain_live_settle(&mut explicit, 140_000_000);
        invoke(&mut explicit, choice);
        live_frame(&mut explicit, 200_000_000);

        let mut s = setup();
        let target = s.engine.document().working.target.unwrap();
        let raster_before = s.engine.document().target_raster(target).unwrap().identity();
        let settles_before = s.engine.backend().live_settle_submits;
        let size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(810);

        s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 92.0))).unwrap();
        s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 42.0))).unwrap();
        live_frame(&mut s, 120_000_000);

        assert!(s.dispatch(UiAction::SelectBrush { id: u32::MAX }).is_err());
        assert!(!s.controls.active_settings.is_empty(), "{choice:?}: refused choice keeps held slider");

        invoke(&mut s, choice);
        drain_live_settle(&mut s, 140_000_000);
        let lift = s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 64.0))).unwrap();
        assert!(!lift.control_admitted, "{choice:?}: late lift after finished choice is ignored");
        live_frame(&mut s, 200_000_000);

        let space = s.engine.document().composition().color.space;
        let saved_pb = s.tools.brush_in_for(DefaultBrushPreset::Paintbrush as u32, space, false).unwrap();
        assert_eq!(saved_pb.diameter, 42.0, "{choice:?}: paintbrush finishes at 42");
        assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), raster_before, "{choice:?}: line updated to 42");
        assert_eq!(s.engine.backend().live_settle_submits, settles_before + 1, "{choice:?}: one settle submitted");
        assert_eq!(s.engine.undo_len(), explicit.engine.undo_len(), "{choice:?}: same drawing undo steps as explicit Up + choice");
        assert_eq!(s.brush_history.can(false), explicit.brush_history.can(false), "{choice:?}: same brush undo availability as explicit Up + choice");
        assert!(s.controls.active_settings.is_empty());

        if choice == CommandId::Pencil {
            assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
            let pencil_size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
            let cid2 = UiSession::<Recorder>::test_contact_id(811);
            assert!(s.dispatch(ControlInput::down(pencil_size_ref, cid2, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 25.0))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::up(cid2, test_setting_action("size", ContactPhase::Up, 33.0))).unwrap().control_admitted);
            assert_eq!(s.engine.configured_brush().diameter, 33.0);
        } else {
            assert!(s.cropping());
            let angle_ref = test_setting_ref(&mut s, ControlSurface::ToolPanel, "crop_angle");
            let cid2 = UiSession::<Recorder>::test_contact_id(812);
            assert!(s.dispatch(ControlInput::down(angle_ref, cid2, s.state.phone.turn_generation, test_setting_action("crop_angle", ContactPhase::Down, 0.0))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::up(cid2, test_setting_action("crop_angle", ContactPhase::Up, 0.2))).unwrap().control_admitted);
        }
    }
}

#[test]
fn edit_last_stroke_size_waits_once_and_projects_up_during_pending_rename() {
    for kept in [false, true] {
        let mut s = session(Platform::Gtk);
        select_dry_paintbrush(&mut s);
        let pb = DefaultBrushPreset::Paintbrush as u32;
        s.dispatch(UiAction::SetBrushSize { value: 92.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        draw_live_stroke(&mut s, 10_000_000);
        let op = request_library_rename(&mut s);

        let size_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(820);
        assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 92.0))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 42.0))).unwrap().control_admitted);
        let settles_before = s.engine.backend().live_settle_submits;

        let up = s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 64.0))).unwrap();
        assert!(up.control_admitted, "kept={kept}: queued Up reports admitted");
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "kept={kept}: Up projects 64 immediately");
        assert_eq!(s.queued_brush_actions().count(), 1);
        assert!(!s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted, "kept={kept}: late Cancel after queued Up ignored");
        s.input(UiInput::Blur).unwrap();
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "kept={kept}: Blur leaves projected 64");

        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
        drain_live_settle(&mut s, 140_000_000);
        assert!((s.tools.brush(pb).unwrap().diameter - 64.0).abs() < 1e-3, "kept={kept}: stored 64");
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "kept={kept}: visible 64");
        assert_eq!(s.engine.backend().live_settle_submits, settles_before + 1, "kept={kept}: one settle");
        assert!(!s.has_queued_brush_input());

        let cid2 = UiSession::<Recorder>::test_contact_id(821);
        let size_ref2 = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        assert!(s.dispatch(ControlInput::down(size_ref2, cid2, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 64.0))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(cid2, test_setting_action("size", ContactPhase::Up, 50.0))).unwrap().control_admitted);
        drain_live_settle(&mut s, 200_000_000);
        assert!((s.tools.brush(pb).unwrap().diameter - 50.0).abs() < 1e-3);
    }
}

fn pen_at_time(s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ts: u64) {
    s.pen(PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: s.state.camera.revision,
        surface_position: Point { x: pos[0], y: pos[1] }, pressure: 1.0,
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
    });
}

fn valueless(id: &str, phase: ContactPhase) -> UiAction {
    UiAction::ToolSettingContact { id: id.into(), phase, value: None, gesture_id: 0 }
}

fn shown_val(s: &UiSession<Recorder>, id: &str) -> f32 {
    let from_state = s.state.tool_settings.iter().find(|f| f.id == id).unwrap().value;
    let from_bound = s.bound_setting(id).unwrap().value;
    assert!((from_state - from_bound).abs() < 1e-4, "{id}: state={from_state} vs bound={from_bound}");
    from_state
}

fn assert_shown(s: &UiSession<Recorder>, id: &str, expected: f32, label: &str) {
    let shown = shown_val(s, id);
    assert!((shown - expected).abs() < 1e-3, "{label}: {id} shows {shown}, expected {expected}");
}

fn assert_line(s: &UiSession<Recorder>, id: &str, expected: f32, label: &str) {
    let drawn = crate::tool_settings::value(s.engine.live_edit_accepted_brush().unwrap(), id).unwrap();
    assert!((drawn - expected).abs() < 1e-3, "{label}: the line has {id} {drawn}, expected {expected}");
}

fn press_setting(s: &mut UiSession<Recorder>, contact: u64, id: &str) {
    let source = test_setting_ref(s, ControlSurface::Toolbar, id);
    let press = ControlInput::down(source, UiSession::<Recorder>::test_contact_id(contact), s.state.phone.turn_generation, valueless(id, ContactPhase::Down));
    assert!(s.dispatch(press).unwrap().control_admitted);
}

fn move_setting(s: &mut UiSession<Recorder>, contact: u64, id: &str, value: f32) {
    let drag = ControlInput::moved(UiSession::<Recorder>::test_contact_id(contact), test_setting_action(id, ContactPhase::Move, value));
    assert!(s.dispatch(drag).unwrap().control_admitted);
}

fn release_setting(s: &mut UiSession<Recorder>, contact: u64, id: &str, value: Option<f32>) {
    let action = value.map_or_else(|| valueless(id, ContactPhase::Up), |value| test_setting_action(id, ContactPhase::Up, value));
    assert!(s.dispatch(ControlInput::up(UiSession::<Recorder>::test_contact_id(contact), action)).unwrap().control_admitted);
}

fn run_until_settle_is_held(s: &mut UiSession<Recorder>, start_ns: u64) -> u64 {
    let mut now = start_ns;
    while s.engine.backend().held_publications.is_empty() {
        assert!(now < start_ns + 16 * 16_000_000, "no settle reached the renderer");
        live_frame(s, now);
        now += 16_000_000;
    }
    assert_eq!(s.engine.backend().held_publications.len(), 1, "one settle is held");
    now
}

fn answer_held_settle(s: &mut UiSession<Recorder>, drawn: bool) {
    s.engine.backend_mut().hold_captures = false;
    if drawn {
        let (_, _, tile) = publish_unbacked_held(s);
        back_held_tile(&tile, 128);
    } else {
        let (_, publication) = s.engine.backend_mut().held_publications.pop().unwrap();
        publication.publish(Err("refused".into())).unwrap();
    }
}

fn request_library_rename(s: &mut UiSession<Recorder>) -> Box<crate::brush_library::BrushLibraryOp> {
    use crate::{BrushLibraryAction, LibraryKey};
    s.configure_workspace_manager(ManagedWorkspace {
        id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
    }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
    s.state.requests.iter().rev().find_map(|r| match &r.kind {
        HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
        _ => None,
    }).unwrap()
}

fn make_even_pen_session(erasing: bool) -> UiSession<Recorder> {
    let gpen = DefaultBrushPreset::GPen as u32;
    let mut s = session(Platform::Gtk);
    if erasing {
        s.select_brush_preserving_recent(gpen, false).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 0.9 }).unwrap();
        invoke(&mut s, CommandId::Eraser);
        s.select_brush_preserving_recent(gpen, true).unwrap();
    } else {
        s.select_brush(gpen).unwrap();
    }
    s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
    s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    s.brush_history = Default::default();
    s
}

fn make_size_peak_session(erasing: bool) -> UiSession<Recorder> {
    let mut s = make_even_pen_session(erasing);
    let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid = UiSession::<Recorder>::test_contact_id(10);
    assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
    pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
    assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
    pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
    assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 8.0))).unwrap().control_admitted);
    pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
    pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
    live_frame(&mut s, 60_000_000);
    live_frame(&mut s, 76_000_000);
    assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 12.0))).unwrap().control_admitted);
    assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3, "held participating slider keeps showing its own value 12");
    assert!(s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 12.0))).unwrap().control_admitted);
    live_frame(&mut s, 92_000_000);
    s.brush_history = Default::default();
    assert!((s.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
    assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 8.0).abs() < 1e-3);
    assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3, "fresh display stays at released value 12");
    assert!((brush_sliders(&s).into_iter().find(|f| f.id == "size").unwrap().value - 12.0).abs() < 1e-3);
    s
}

fn draw_line_with_peak(s: &mut UiSession<Recorder>, contact: u64, id: &str, base: f32, peak: f32) {
    press_setting(s, contact, id);
    pen_at_time(s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
    move_setting(s, contact, id, peak);
    pen_at_time(s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
    move_setting(s, contact, id, base);
    pen_at_time(s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
    pen_at_time(s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
}

fn make_flow_peak_session() -> UiSession<Recorder> {
    let mut s = make_even_pen_session(false);
    s.dispatch(UiAction::SetBrushStrength { value: 0.4 }).unwrap();
    draw_line_with_peak(&mut s, 11, "flow", 0.4, 0.8);
    live_frame(&mut s, 60_000_000);
    live_frame(&mut s, 76_000_000);
    release_setting(&mut s, 11, "flow", Some(0.5));
    live_frame(&mut s, 92_000_000);
    s.brush_history = Default::default();
    assert_shown(&s, "flow", 0.5, "a line with changing Strength");
    assert_line(&s, "flow", 0.4, "a line with changing Strength");
    s
}

#[test]
fn edit_last_stroke_varied_stroke_peak_table_undo_redo_flow_zero_eraser_rename_refusal_and_quick_release() {
    use layer_render::Dab;

    let gpen = DefaultBrushPreset::GPen as u32;
    let drain_capturing_dabs = |s: &mut UiSession<Recorder>, start_ns: u64| -> Vec<Dab> {
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(s, start_ns);
        s.engine.backend().recorded_dabs.clone()
    };

    for erasing in [false, true] {
        let mut s = make_size_peak_session(erasing);
        let draw_before = s.tools.brush_in_for(gpen, layer_core::color::RgbSpace::Srgb, false).unwrap().diameter;
        invoke(&mut s, CommandId::EditLastStroke);
        assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3, "toggle off leaves slider at 12");
        invoke(&mut s, CommandId::EditLastStroke);
        assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3, "toggle on leaves slider at 12");
        assert_eq!(s.poll_edit_last_stroke_frame(100_000_000), 0, "no per-frame rebuild when steady");

        let settles_before = s.engine.backend().live_settle_submits;
        let doc_cp_before = s.engine.checkpoint();
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(20);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
        assert!((shown_val(&s, "size") - 36.0).abs() < 1e-3);
        assert!(s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 36.0))).unwrap().control_admitted);
        let dabs = drain_capturing_dabs(&mut s, 120_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles_before + 1, "erasing={erasing}: row 1 one settle");
        assert!((s.engine.configured_brush().diameter - 36.0).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 36.0).abs() < 1e-3);
        assert!((dabs.last().unwrap().radii[0] * 2.0 - 36.0).abs() < 0.8, "erasing={erasing}: last print scaled 8->36, got {}", dabs.last().unwrap().radii[0] * 2.0);
        assert!(dabs.iter().any(|d| (d.radii[0] * 2.0 - 108.0).abs() < 1.5), "erasing={erasing}: middle scaled 24->108");
        assert!(s.brush_history.can(false));
        assert_ne!(s.engine.checkpoint(), doc_cp_before);
        if erasing {
            assert!((s.tools.brush_in_for(gpen, layer_core::color::RgbSpace::Srgb, false).unwrap().diameter - draw_before).abs() < 1e-3, "borrowed eraser leaves drawing brush untouched");
        }
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        drain_live_settle(&mut s, 180_000_000);
        assert!((s.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 12.0).abs() < 1e-3);
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
        drain_live_settle(&mut s, 240_000_000);
        assert!((s.engine.configured_brush().diameter - 36.0).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 36.0).abs() < 1e-3);
        let cp_amended = s.engine.checkpoint();
        invoke(&mut s, CommandId::Undo);
        assert_ne!(s.engine.checkpoint(), cp_amended);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.checkpoint(), cp_amended);
        if erasing {
            assert!((s.tools.brush_in_for(gpen, layer_core::color::RgbSpace::Srgb, false).unwrap().diameter - draw_before).abs() < 1e-3);
        }

        let mut s2 = make_size_peak_session(erasing);
        let settles2 = s2.engine.backend().live_settle_submits;
        let cp2 = s2.engine.checkpoint();
        let sz_ref2 = test_setting_ref(&mut s2, ControlSurface::Toolbar, "size");
        let cid2 = UiSession::<Recorder>::test_contact_id(21);
        assert!(s2.dispatch(ControlInput::down(sz_ref2, cid2, s2.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s2.dispatch(ControlInput::moved(cid2, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
        live_frame(&mut s2, 110_000_000);
        assert!(s2.dispatch(ControlInput::moved(cid2, test_setting_action("size", ContactPhase::Move, 8.0))).unwrap().control_admitted);
        assert!(!s2.engine.live_edit_preview_active(), "returning to lift value 8 cancels in-flight preview");
        assert!(s2.dispatch(ControlInput::up(cid2, test_setting_action("size", ContactPhase::Up, 8.0))).unwrap().control_admitted);
        drain_live_settle(&mut s2, 130_000_000);
        assert!((s2.engine.configured_brush().diameter - 8.0).abs() < 1e-3, "row 2 preset written to 8");
        assert_eq!(s2.engine.backend().live_settle_submits, settles2, "row 2 stroke unchanged (0 settles)");
        assert_eq!(s2.engine.checkpoint(), cp2);
        assert!(s2.brush_history.can(false));
        s2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        drain_live_settle(&mut s2, 190_000_000);
        assert!((s2.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
        s2.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
        drain_live_settle(&mut s2, 250_000_000);
        assert!((s2.engine.configured_brush().diameter - 8.0).abs() < 1e-3);

        let mut s3 = make_size_peak_session(erasing);
        let settles3 = s3.engine.backend().live_settle_submits;
        let sz_ref3 = test_setting_ref(&mut s3, ControlSurface::Toolbar, "size");
        let cid3 = UiSession::<Recorder>::test_contact_id(22);
        assert!(s3.dispatch(ControlInput::down(sz_ref3, cid3, s3.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s3.dispatch(ControlInput::moved(cid3, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
        assert!(s3.dispatch(ControlInput::moved(cid3, test_setting_action("size", ContactPhase::Move, 12.0))).unwrap().control_admitted);
        assert!(s3.dispatch(ControlInput::up(cid3, test_setting_action("size", ContactPhase::Up, 12.0))).unwrap().control_admitted);
        let dabs3 = drain_capturing_dabs(&mut s3, 120_000_000);
        assert_eq!(s3.engine.backend().live_settle_submits, settles3 + 1, "row 3 settles drawing to 12");
        assert!(!s3.brush_history.can(false), "row 3 writes no preset / no brush undo");
        assert!((s3.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
        assert!((s3.engine.live_edit_accepted_brush().unwrap().diameter - 12.0).abs() < 1e-3);
        assert!((dabs3.last().unwrap().radii[0] * 2.0 - 12.0).abs() < 0.8, "row 3 last print scaled 8->12, got {}", dabs3.last().unwrap().radii[0] * 2.0);
        assert!(dabs3.iter().any(|d| (d.radii[0] * 2.0 - 36.0).abs() < 1.0), "row 3 middle scaled 24->36");
        let cp3_amended = s3.engine.checkpoint();
        invoke(&mut s3, CommandId::Undo);
        assert_ne!(s3.engine.checkpoint(), cp3_amended);
        invoke(&mut s3, CommandId::Redo);
        assert_eq!(s3.engine.checkpoint(), cp3_amended);

        for mode in 0u8..3 {
            let mut s4 = make_size_peak_session(erasing);
            let settles4 = s4.engine.backend().live_settle_submits;
            let cp4 = s4.engine.checkpoint();
            let sz_ref4 = test_setting_ref(&mut s4, ControlSurface::Toolbar, "size");
            let cid4 = UiSession::<Recorder>::test_contact_id(23 + u64::from(mode));
            assert!(s4.dispatch(ControlInput::down(sz_ref4, cid4, s4.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
            match mode {
                0 => { assert!(s4.dispatch(ControlInput::up(cid4, valueless("size", ContactPhase::Up))).unwrap().control_admitted); }
                1 => { assert!(s4.dispatch(ControlInput::lost(cid4)).unwrap().control_admitted); }
                _ => {
                    assert!(s4.dispatch(ControlInput::moved(cid4, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
                    live_frame(&mut s4, 110_000_000);
                    assert!(s4.dispatch(ControlInput::cancel(cid4)).unwrap().control_admitted);
                }
            }
            drain_live_settle(&mut s4, 140_000_000);
            assert_eq!(s4.engine.backend().live_settle_submits, settles4, "erasing={erasing} mode={mode}: stroke unchanged");
            assert_eq!(s4.engine.checkpoint(), cp4);
            assert!(!s4.brush_history.can(false), "erasing={erasing} mode={mode}: preset unchanged");
            assert!((s4.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
            assert!((shown_val(&s4, "size") - 12.0).abs() < 1e-3);
            if erasing {
                assert!((s4.tools.brush_in_for(gpen, layer_core::color::RgbSpace::Srgb, false).unwrap().diameter - draw_before).abs() < 1e-3);
            }
        }
    }

    for zero_ref in [false, true] {
        let mut s = session(Platform::Gtk);
        let brush_id = if zero_ref { DefaultBrushPreset::HogFlat as u32 } else { gpen };
        s.select_brush(brush_id).unwrap();
        let _ = s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 });
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: if zero_ref { 0.0 } else { 0.4 } }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        let controls = s.test_controls();
        let sz_ref = controls.find_action(ControlSurface::Toolbar, &test_setting_action("size", ContactPhase::Down, 0.0)).unwrap();
        let fl_ref = controls.find_action(ControlSurface::Toolbar, &test_setting_action("flow", ContactPhase::Down, 0.0)).unwrap();
        let (c_fl, c_sz) = (UiSession::<Recorder>::test_contact_id(40), UiSession::<Recorder>::test_contact_id(41));
        assert!(s.dispatch(ControlInput::down(fl_ref, c_fl, s.state.phone.turn_generation, valueless("flow", ContactPhase::Down))).unwrap().control_admitted);
        if zero_ref {
            assert!(s.dispatch(ControlInput::down(sz_ref, c_sz, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        }
        pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
        if zero_ref {
            assert!(s.dispatch(ControlInput::moved(c_sz, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::moved(c_fl, test_setting_action("flow", ContactPhase::Move, 0.8))).unwrap().control_admitted);
        }
        pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
        if !zero_ref {
            assert!(s.dispatch(ControlInput::moved(c_fl, test_setting_action("flow", ContactPhase::Move, 0.4))).unwrap().control_admitted);
        }
        pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        if zero_ref {
            assert!(s.dispatch(ControlInput::up(c_sz, test_setting_action("size", ContactPhase::Up, 12.0))).unwrap().control_admitted);
        }
        assert!(s.dispatch(ControlInput::up(c_fl, test_setting_action("flow", ContactPhase::Up, 0.5))).unwrap().control_admitted);
        live_frame(&mut s, 92_000_000);
        s.brush_history = Default::default();

        let lift_flow = if zero_ref { 0.0 } else { 0.4 };
        assert!((s.engine.configured_brush().flow - 0.5).abs() < 1e-3);
        assert!((shown_val(&s, "flow") - 0.5).abs() < 1e-3, "zero_ref={zero_ref}: flow shows working 0.5");
        assert!((s.engine.live_edit_accepted_brush().unwrap().flow - lift_flow).abs() < 1e-3);

        let fl_ref2 = test_setting_ref(&mut s, ControlSurface::Toolbar, "flow");
        let settles_before = s.engine.backend().live_settle_submits;
        let c1 = UiSession::<Recorder>::test_contact_id(42);
        assert!(s.dispatch(ControlInput::down(fl_ref2, c1, s.state.phone.turn_generation, valueless("flow", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c1, valueless("flow", ContactPhase::Up))).unwrap().control_admitted);
        assert_eq!(s.engine.backend().live_settle_submits, settles_before);
        assert!(!s.brush_history.can(false));

        let c2 = UiSession::<Recorder>::test_contact_id(43);
        assert!(s.dispatch(ControlInput::down(fl_ref2, c2, s.state.phone.turn_generation, valueless("flow", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(c2, test_setting_action("flow", ContactPhase::Move, 0.9))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(c2, test_setting_action("flow", ContactPhase::Move, lift_flow))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c2, test_setting_action("flow", ContactPhase::Up, lift_flow))).unwrap().control_admitted);
        drain_live_settle(&mut s, 120_000_000);
        assert!((s.engine.configured_brush().flow - lift_flow).abs() < 1e-3);
        assert_eq!(s.engine.backend().live_settle_submits, settles_before, "zero_ref={zero_ref}: return to lift value settles nothing");
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        drain_live_settle(&mut s, 160_000_000);
        assert!((s.engine.configured_brush().flow - 0.5).abs() < 1e-3);

        let c3 = UiSession::<Recorder>::test_contact_id(44);
        let settles_req = s.engine.backend().live_settle_submits;
        assert!(s.dispatch(ControlInput::down(fl_ref2, c3, s.state.phone.turn_generation, valueless("flow", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c3, test_setting_action("flow", ContactPhase::Up, 0.6))).unwrap().control_admitted);
        drain_live_settle(&mut s, 200_000_000);
        assert!((s.engine.configured_brush().flow - 0.6).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().flow - 0.6).abs() < 1e-3);
        assert!(s.engine.backend().live_settle_submits > settles_req);
    }

    for kept in [false, true] {
        let mut s = make_size_peak_session(false);
        let op = request_library_rename(&mut s);
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(60);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 36.0))).unwrap().control_admitted);
        assert_eq!(s.queued_brush_actions().count(), 1);
        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
        drain_live_settle(&mut s, 160_000_000);
        assert!((s.tools.brush(gpen).unwrap().diameter - 36.0).abs() < 1e-3, "kept={kept}: stored 36");
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 36.0).abs() < 1e-3);
    }

    {
        let mut s = make_size_peak_session(false);
        let controls = s.test_controls();
        let sz_ref = controls.find_action(ControlSurface::Toolbar, &test_setting_action("size", ContactPhase::Down, 0.0)).unwrap();
        let fl_ref = controls.find_action(ControlSurface::Toolbar, &test_setting_action("flow", ContactPhase::Down, 0.0)).unwrap();
        let (c1, c2) = (UiSession::<Recorder>::test_contact_id(70), UiSession::<Recorder>::test_contact_id(71));
        assert!(s.dispatch(ControlInput::down(sz_ref, c1, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(c1, test_setting_action("size", ContactPhase::Move, 36.0))).unwrap().control_admitted);
        live_frame(&mut s, 110_000_000);
        assert!(!s.dispatch(ControlInput::down(fl_ref, c2, s.state.phone.turn_generation, test_setting_action("flow", ContactPhase::Down, 0.2))).unwrap().control_admitted, "overlapping control refused while preview pending");
        assert!(s.dispatch(ControlInput::up(c1, test_setting_action("size", ContactPhase::Up, 36.0))).unwrap().control_admitted);
        drain_live_settle(&mut s, 160_000_000);
        assert!((s.engine.configured_brush().diameter - 36.0).abs() < 1e-3);
    }

    {
        let mut s = make_size_peak_session(false);
        s.engine.backend_mut().hold_captures = true;
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let (c1, c2) = (UiSession::<Recorder>::test_contact_id(80), UiSession::<Recorder>::test_contact_id(81));
        assert!(s.dispatch(ControlInput::down(sz_ref, c1, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c1, test_setting_action("size", ContactPhase::Up, 36.0))).unwrap().control_admitted);
        let now = run_until_settle_is_held(&mut s, 120_000_000);
        let sz_ref2 = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        assert!(s.dispatch(ControlInput::down(sz_ref2, c2, s.state.phone.turn_generation, valueless("size", ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c2, test_setting_action("size", ContactPhase::Up, 8.0))).unwrap().control_admitted);
        answer_held_settle(&mut s, true);
        drain_live_settle(&mut s, now + 16_000_000);
        assert!((s.engine.configured_brush().diameter - 8.0).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 8.0).abs() < 1e-3, "second quick release back to 8 settles after first");
    }

    {
        let mut s = make_size_peak_session(false);
        assert!((shown_val(&s, "size") - 12.0).abs() < 1e-3);
        s.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut s, 90, PenPhase::Down, [120.0, 320.0], 200_000_000);
        pen_at_time(&mut s, 91, PenPhase::Move, [200.0, 320.0], 210_000_000);
        pen_at_time(&mut s, 92, PenPhase::Up, [240.0, 320.0], 220_000_000);
        live_frame(&mut s, 240_000_000);
        live_frame(&mut s, 260_000_000);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 12.0).abs() < 1e-3, "next pen Down takes stored setting 12");
    }
}

#[test]
fn edit_last_stroke_gpen_varied_size_amend_and_participating_slider_cancel_timing() {
    let gpen = DefaultBrushPreset::GPen as u32;
    let valueless = |phase: ContactPhase| UiAction::ToolSettingContact { id: "size".into(), phase, value: None, gesture_id: 0 };
    let setup = || {
        let mut s = session(Platform::Gtk);
        s.select_brush(gpen).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        s
    };

    {
        let mut s = setup();
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(100);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless(ContactPhase::Down))).unwrap().control_admitted);
        pen_at_time(&mut s, 1, PenPhase::Down, [100.0, 400.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [200.0, 400.0], 20_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
        pen_at_time(&mut s, 3, PenPhase::Move, [300.0, 400.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Move, [400.0, 400.0], 40_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 16.0))).unwrap().control_admitted);
        pen_at_time(&mut s, 5, PenPhase::Move, [500.0, 400.0], 50_000_000);
        pen_at_time(&mut s, 6, PenPhase::Move, [600.0, 400.0], 60_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 8.0))).unwrap().control_admitted);
        pen_at_time(&mut s, 7, PenPhase::Move, [700.0, 400.0], 70_000_000);
        pen_at_time(&mut s, 8, PenPhase::Move, [800.0, 400.0], 80_000_000);
        pen_at_time(&mut s, 9, PenPhase::Up, [820.0, 400.0], 90_000_000);
        assert!(s.dispatch(ControlInput::up(cid, test_setting_action("size", ContactPhase::Up, 8.0))).unwrap().control_admitted);
        live_frame(&mut s, 110_000_000);
        live_frame(&mut s, 126_000_000);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 8.0).abs() < 1e-3);

        let sz_ref2 = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid2 = UiSession::<Recorder>::test_contact_id(101);
        assert!(s.dispatch(ControlInput::down(sz_ref2, cid2, s.state.phone.turn_generation, valueless(ContactPhase::Down))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(cid2, test_setting_action("size", ContactPhase::Up, 12.0))).unwrap().control_admitted);
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 150_000_000);
        let dabs = s.engine.backend().recorded_dabs.clone();
        let (x_min, x_max) = (dabs.first().unwrap().center.x, dabs.last().unwrap().center.x);
        let at_frac = |t: f32| {
            let x = x_min + (x_max - x_min) * t;
            dabs.iter().min_by(|a, b| (a.center.x - x).abs().total_cmp(&(b.center.x - x).abs())).unwrap().radii[0] * 2.0
        };
        let (d0, d1, d2, d3) = (at_frac(0.05), at_frac(0.38), at_frac(0.66), at_frac(0.95));
        assert!((d0 - 12.0).abs() < 1.0 && (d1 - 36.0).abs() < 1.0 && (d2 - 24.0).abs() < 1.0 && (d3 - 12.0).abs() < 1.0,
            "amended G-Pen diameters must scale 8->24->16->8 at 12 to 12->36->24->12: got ({d0}, {d1}, {d2}, {d3})");
        let peak_t = (dabs.iter().max_by(|a, b| a.radii[0].total_cmp(&b.radii[0])).unwrap().center.x - x_min) / (x_max - x_min);
        assert!(peak_t > 0.2 && peak_t < 0.55, "peak stays on ordinal segment 24->36, peak_t={peak_t}");
    }

    {
        let mut s = setup();
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(102);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless(ContactPhase::Down))).unwrap().control_admitted);
        pen_at_time(&mut s, 1, PenPhase::Down, [40.0, 200.0], 10_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
        pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        assert!((s.engine.configured_brush().diameter - 8.0).abs() < 1e-3);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 8.0).abs() < 1e-3, "mid-stroke cancel ends stroke at 8");
        assert!((s.state.tool_settings.iter().find(|f| f.id == "size").unwrap().value - 8.0).abs() < 1e-3);
    }

    {
        let mut s = setup();
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(103);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless(ContactPhase::Down))).unwrap().control_admitted);
        pen_at_time(&mut s, 1, PenPhase::Down, [40.0, 200.0], 10_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
        pen_at_time(&mut s, 3, PenPhase::Up, [240.0, 200.0], 30_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 8.0).abs() < 1e-3);
    }

    {
        let mut s = setup();
        let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid = UiSession::<Recorder>::test_contact_id(104);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid, s.state.phone.turn_generation, valueless(ContactPhase::Down))).unwrap().control_admitted);
        pen_at_time(&mut s, 1, PenPhase::Down, [40.0, 200.0], 10_000_000);
        assert!(s.dispatch(ControlInput::moved(cid, test_setting_action("size", ContactPhase::Move, 24.0))).unwrap().control_admitted);
        pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
        pen_at_time(&mut s, 3, PenPhase::Up, [260.0, 200.0], 30_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        live_frame(&mut s, 92_000_000);
        assert!((s.engine.configured_brush().diameter - 8.0).abs() < 1e-3, "post-Up cancel restores setting");
        assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 24.0).abs() < 1e-3, "post-Up cancel leaves finished stroke at 24");
    }
}

#[test]
fn edit_last_stroke_release_at_the_old_peak_redraws_a_line_changed_in_between() {
    for (id, first, original) in [("size", 36.0, 8.0), ("flow", 0.9, 0.4)] {
        for before_pub in [true, false] {
            for rename_mode in [None, Some(false), Some(true)] {
                let label = format!("{id} before_pub={before_pub} rename={rename_mode:?}");
                let mut s = if id == "size" { make_size_peak_session(false) } else { make_flow_peak_session() };
                s.engine.backend_mut().hold_captures = true;
                press_setting(&mut s, 80, id);
                release_setting(&mut s, 80, id, Some(first));
                let now = run_until_settle_is_held(&mut s, 120_000_000);
                if !before_pub {
                    answer_held_settle(&mut s, true);
                    drain_live_settle(&mut s, now);
                    assert_line(&s, id, first, &label);
                }
                let rename = rename_mode.map(|_| request_library_rename(&mut s));
                press_setting(&mut s, 81, id);
                if rename.is_some() {
                    release_setting(&mut s, 81, id, Some(original));
                    assert_eq!(s.queued_brush_actions().count(), 1, "{label}: the second release waits for the rename");
                }
                if before_pub {
                    answer_held_settle(&mut s, true);
                    drain_live_settle(&mut s, now);
                    assert_line(&s, id, first, &label);
                }
                if let Some(op) = rename {
                    if rename_mode == Some(true) {
                        let loc = s.localization().clone();
                        let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
                        s.apply_accepted_brush_op(None, None, receipt).unwrap();
                    } else {
                        s.finish_rejected_brush_op(op.history_step_id());
                    }
                } else {
                    move_setting(&mut s, 81, id, original);
                    release_setting(&mut s, 81, id, Some(original));
                }
                drain_live_settle(&mut s, now + 320_000_000);
                let stored = crate::tool_settings::value(s.engine.configured_brush(), id).unwrap();
                assert!((stored - original).abs() < 1e-3, "{label}: the brush keeps {original}, got {stored}");
                assert_line(&s, id, original, &label);
                assert_shown(&s, id, original, &label);

                s.engine.backend_mut().recorded_dabs.clear();
                pen_at_time(&mut s, 90, PenPhase::Down, [80.0, 340.0], now + 400_000_000);
                pen_at_time(&mut s, 91, PenPhase::Move, [200.0, 340.0], now + 410_000_000);
                pen_at_time(&mut s, 92, PenPhase::Up, [260.0, 340.0], now + 420_000_000);
                live_frame(&mut s, now + 440_000_000);
                live_frame(&mut s, now + 460_000_000);
                assert_line(&s, id, original, &format!("{label} next stroke"));
                assert_shown(&s, id, original, &format!("{label} next stroke"));
            }
        }
    }
}

#[test]
fn edit_last_stroke_readouts_show_the_latest_request_until_the_line_answers() {
    {
        let mut s = make_size_peak_session(false);
        s.engine.backend_mut().hold_captures = true;
        press_setting(&mut s, 90, "size");
        release_setting(&mut s, 90, "size", Some(36.0));
        assert_shown(&s, "size", 36.0, "right after the release");
        let now = run_until_settle_is_held(&mut s, 120_000_000);
        assert_shown(&s, "size", 36.0, "while the line is drawn");
        press_setting(&mut s, 91, "size");
        assert_shown(&s, "size", 36.0, "second press without a value");
        release_setting(&mut s, 91, "size", None);
        assert_shown(&s, "size", 36.0, "second release without a value");
        answer_held_settle(&mut s, true);
        drain_live_settle(&mut s, now);
        assert_line(&s, "size", 36.0, "first release");
        assert_shown(&s, "size", 36.0, "after the line is drawn");
    }

    {
        let mut s = make_size_peak_session(false);
        s.engine.backend_mut().hold_captures = true;
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.35 }).unwrap();
        assert_shown(&s, "size", 12.0, "another setting was changed");
        let now = run_until_settle_is_held(&mut s, 120_000_000);
        assert_shown(&s, "size", 12.0, "another setting is being drawn");
        answer_held_settle(&mut s, true);
        drain_live_settle(&mut s, now);
        assert_line(&s, "hardness", 0.35, "another setting");
        assert_shown(&s, "size", 12.0, "another setting is drawn");
        assert!((s.engine.configured_brush().diameter - 12.0).abs() < 1e-3);
    }

    for drawn in [true, false] {
        let label = format!("Size then Strength, drawn={drawn}");
        let mut s = make_size_peak_session(false);
        s.engine.backend_mut().hold_captures = true;
        press_setting(&mut s, 92, "size");
        release_setting(&mut s, 92, "size", Some(36.0));
        press_setting(&mut s, 93, "flow");
        release_setting(&mut s, 93, "flow", Some(0.5));
        assert_shown(&s, "size", 36.0, &label);
        assert_shown(&s, "flow", 0.5, &label);
        let now = run_until_settle_is_held(&mut s, 120_000_000);
        assert_shown(&s, "size", 36.0, &label);
        assert_shown(&s, "flow", 0.5, &label);
        answer_held_settle(&mut s, drawn);
        let accepted_size = if drawn { 36.0 } else { 8.0 };
        s.frame(now, now).unwrap();
        assert!(s.engine.live_edit_settle_pending(), "{label}: Strength is still to draw");
        assert_shown(&s, "size", 36.0, &label);
        assert_shown(&s, "flow", 0.5, &label);
        drain_live_settle(&mut s, now + 16_000_000);
        assert_line(&s, "size", accepted_size, &label);
        assert_line(&s, "flow", 0.5, &label);
        assert_shown(&s, "size", 36.0, &label);
        assert_shown(&s, "flow", 0.5, &label);
    }

    {
        let mut s = make_even_pen_session(false);
        press_setting(&mut s, 94, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
        move_setting(&mut s, 94, "size", 24.0);
        pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
        release_setting(&mut s, 94, "size", Some(12.0));
        press_setting(&mut s, 95, "size");
        pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        assert_line(&s, "size", 12.0, "held thumb");
        assert_shown(&s, "size", 12.0, "held thumb keeps its own setting");
        release_setting(&mut s, 95, "size", None);
        assert_shown(&s, "size", 12.0, "thumb released without a move");
    }
}

#[test]
fn edit_last_stroke_reset_returns_a_line_with_changing_size_to_the_default() {
    {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        let default_size = s.engine.configured_brush().diameter;
        press_setting(&mut s, 96, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
        move_setting(&mut s, 96, "size", default_size * 2.0);
        pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
        move_setting(&mut s, 96, "size", default_size);
        pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
        release_setting(&mut s, 96, "size", Some(default_size));
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        assert_line(&s, "size", default_size, "at default before Reset");
        assert_shown(&s, "size", default_size, "at default before Reset");
        let settles = s.engine.backend().live_settle_submits;
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
        drain_live_settle(&mut s, 120_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles, "already at default leaves 18->36->18 unchanged");
    }

    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        let default_size = s.tools.defaults_of(DefaultBrushPreset::GPen as u32, "size", layer_core::color::RgbSpace::Srgb).unwrap().diameter;
        assert!((default_size - 18.0).abs() < 1e-3);
        let (blank, undo_before_line) = (s.engine.checkpoint(), s.engine.undo_len());
        press_setting(&mut s, 97, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [140.0, 200.0], 20_000_000);
        move_setting(&mut s, 97, "size", 40.0);
        pen_at_time(&mut s, 3, PenPhase::Move, [240.0, 200.0], 30_000_000);
        move_setting(&mut s, 97, "size", 15.0);
        pen_at_time(&mut s, 4, PenPhase::Move, [340.0, 200.0], 40_000_000);
        pen_at_time(&mut s, 5, PenPhase::Up, [380.0, 200.0], 50_000_000);
        release_setting(&mut s, 97, "size", Some(15.0));
        live_frame(&mut s, 70_000_000);
        live_frame(&mut s, 86_000_000);
        press_setting(&mut s, 98, "size");
        release_setting(&mut s, 98, "size", Some(30.0));
        drain_live_settle(&mut s, 120_000_000);
        assert_line(&s, "size", 30.0, "dragged to 30");

        s.engine.backend_mut().recorded_dabs.clear();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
        drain_live_settle(&mut s, 200_000_000);
        let dabs = s.engine.backend().recorded_dabs.clone();
        assert!((dabs.first().unwrap().radii[0] * 2.0 - 9.6).abs() < 0.8, "Reset 8->9.6, got {}", dabs.first().unwrap().radii[0] * 2.0);
        assert!(dabs.iter().any(|d| (d.radii[0] * 2.0 - 48.0).abs() < 1.0), "Reset 40->48");
        assert!((dabs.last().unwrap().radii[0] * 2.0 - 18.0).abs() < 0.8, "Reset 15->18, got {}", dabs.last().unwrap().radii[0] * 2.0);
        assert_line(&s, "size", 18.0, "after Reset");
        assert_shown(&s, "size", 18.0, "after Reset");
        assert!(!s.tools.overrides.get(&s.state.brush.preset).is_some_and(|values| values.contains_key("size")));
        assert_eq!(s.engine.undo_len(), undo_before_line + 1, "the line stays one Undo");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.checkpoint(), blank);
    }

    {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        s.brush_history = Default::default();
        let default_size = s.tools.defaults_of(DefaultBrushPreset::GPen as u32, "size", layer_core::color::RgbSpace::Srgb).unwrap().diameter;
        press_setting(&mut s, 99, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
        move_setting(&mut s, 99, "size", 15.0);
        pen_at_time(&mut s, 2, PenPhase::Move, [200.0, 200.0], 20_000_000);
        pen_at_time(&mut s, 3, PenPhase::Up, [280.0, 200.0], 30_000_000);
        release_setting(&mut s, 99, "size", Some(15.0));
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        s.engine.backend_mut().hold_captures = true;
        press_setting(&mut s, 199, "size");
        release_setting(&mut s, 199, "size", Some(default_size));
        let now = run_until_settle_is_held(&mut s, 100_000_000);
        answer_held_settle(&mut s, false);
        drain_live_settle(&mut s, now);
        assert_line(&s, "size", 15.0, "refused redraw leaves drawing at 15");
        assert_shown(&s, "size", default_size, "refused redraw keeps default visible");

        let (settles, brush_step) = (s.engine.backend().live_settle_submits, s.brush_history.latest_step_id());
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
        drain_live_settle(&mut s, now + 120_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles + 1, "drawing-only Reset after refusal redraws once");
        assert_line(&s, "size", default_size, "after drawing-only Reset");
        assert_eq!(s.brush_history.latest_step_id(), brush_step, "drawing-only Reset records no brush step");
        assert!(!s.tools.overrides.get(&s.state.brush.preset).is_some_and(|values| values.contains_key("size")));
    }

    {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        let default_size = s.tools.defaults_of(DefaultBrushPreset::GPen as u32, "size", layer_core::color::RgbSpace::Srgb).unwrap().diameter;
        press_setting(&mut s, 198, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [80.0, 200.0], 10_000_000);
        move_setting(&mut s, 198, "size", 15.0);
        pen_at_time(&mut s, 2, PenPhase::Move, [200.0, 200.0], 20_000_000);
        pen_at_time(&mut s, 3, PenPhase::Up, [280.0, 200.0], 30_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        release_setting(&mut s, 198, "size", Some(default_size));
        live_frame(&mut s, 92_000_000);
        s.brush_history = Default::default();
        s.engine.backend_mut().hold_captures = true;
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.35 }).unwrap();
        let brush_step = s.brush_history.latest_step_id();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
        assert_eq!(s.brush_history.latest_step_id(), brush_step, "drawing-only Reset after queued direct edit adds no brush step");
        s.engine.backend_mut().hold_captures = false;
        drain_live_settle(&mut s, 120_000_000);
        assert_line(&s, "hardness", 0.35, "queued direct edit applied");
        assert_line(&s, "size", default_size, "drawing-only Reset applied behind queued direct edit");
        assert!(!s.tools.overrides.get(&s.state.brush.preset).is_some_and(|values| values.contains_key("size")));
    }
}

#[test]
fn edit_last_stroke_keeps_a_newer_large_line_as_it_was_drawn() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum FirstLine { Stored, Unchanged, Refused }

    let large_line_waiting_for_its_copy = |id: &str, base: f32, peak: f32| {
        let mut s = make_even_pen_session(false);
        s.engine.backend_mut().tiled_sources = true;
        s.dispatch(UiAction::SetBrushSize { value: 2400.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 0.4 }).unwrap();
        s.engine.backend_mut().hold_captures = true;
        draw_line_with_peak(&mut s, 100, id, base, peak);
        s.frame(60_000_000, 60_000_000).unwrap();
        release_setting(&mut s, 100, id, Some(base));
        assert!(s.engine.raster_backing_pending(), "{id}: the first line waits for its copy");
        assert_line(&s, id, base, "first line");
        assert_shown(&s, id, base, "first line");
        s
    };
    let run_frames = |s: &mut UiSession<Recorder>, start_ns: u64| {
        for frame in 0..40 {
            live_frame(s, start_ns + frame * 16_000_000);
        }
    };
    let answer_first = |s: &mut UiSession<Recorder>, first: FirstLine, copy: Option<layer_core::raster::RasterTile>| {
        match (first, copy) {
            (FirstLine::Stored, Some(tile)) => back_held_tile(&tile, 77),
            (FirstLine::Refused, Some(tile)) => tile.publish(Err("refused".into())).unwrap(),
            _ => s.engine.backend_mut().held_publications.pop().unwrap().1.publish(Ok(Default::default())).unwrap(),
        }
        s.engine.backend_mut().hold_captures = false;
    };

    for (id, base, peak, asked, later) in [("size", 2400.0, 3000.0, 3600.0, 2600.0), ("flow", 0.4, 0.8, 0.6, 0.5)] {
        for first in [FirstLine::Stored, FirstLine::Unchanged, FirstLine::Refused] {
            let label = format!("{id} first={first:?} released before the second line");
            let mut s = large_line_waiting_for_its_copy(id, base, peak);
            press_setting(&mut s, 101, id);
            release_setting(&mut s, 101, id, Some(asked));
            assert_shown(&s, id, asked, &label);
            press_setting(&mut s, 102, id);
            assert_shown(&s, id, asked, &label);
            release_setting(&mut s, 102, id, None);
            assert_shown(&s, id, asked, &label);
            let copy = (first != FirstLine::Unchanged).then(|| publish_unbacked_held(&mut s).2);
            pen_at_time(&mut s, 5, PenPhase::Down, [80.0, 400.0], 70_000_000);
            pen_at_time(&mut s, 6, PenPhase::Move, [180.0, 400.0], 80_000_000);
            pen_at_time(&mut s, 7, PenPhase::Up, [280.0, 400.0], 90_000_000);
            s.frame(100_000_000, 100_000_000).unwrap();
            assert!(!s.engine.has_active_stroke(), "{label}: the second line waits for the redrawn first line");
            assert_shown(&s, id, asked, &label);
            answer_first(&mut s, first, copy);
            run_frames(&mut s, 120_000_000);
            assert_eq!(s.engine.backend().live_settle_submits, usize::from(first == FirstLine::Stored), "{label}: only the first line is redrawn");
            assert_line(&s, id, asked, &label);
            assert_shown(&s, id, asked, &label);

            let label = format!("{id} first={first:?} held through a rename");
            let mut s = large_line_waiting_for_its_copy(id, base, peak);
            let rename = request_library_rename(&mut s);
            press_setting(&mut s, 103, id);
            move_setting(&mut s, 103, id, asked);
            let copy = (first != FirstLine::Unchanged).then(|| publish_unbacked_held(&mut s).2);
            pen_at_time(&mut s, 5, PenPhase::Down, [80.0, 400.0], 70_000_000);
            pen_at_time(&mut s, 6, PenPhase::Move, [180.0, 400.0], 80_000_000);
            s.frame(100_000_000, 100_000_000).unwrap();
            assert_eq!(s.engine.has_active_stroke(), copy.is_some(), "{label}: the second line starts");
            move_setting(&mut s, 103, id, later);
            pen_at_time(&mut s, 7, PenPhase::Move, [240.0, 400.0], 110_000_000);
            pen_at_time(&mut s, 8, PenPhase::Up, [280.0, 400.0], 120_000_000);
            release_setting(&mut s, 103, id, Some(later));
            answer_first(&mut s, first, copy);
            run_frames(&mut s, 130_000_000);
            s.finish_rejected_brush_op(rename.history_step_id());
            run_frames(&mut s, 1_000_000_000);
            let stored = crate::tool_settings::value(s.engine.configured_brush(), id).unwrap();
            assert!((stored - later).abs() < 1e-3, "{label}: the brush keeps {later}, got {stored}");
            assert_eq!(s.engine.backend().live_settle_submits, 0, "{label}: the second line stays as it was drawn");
            assert_line(&s, id, asked, &label);
            assert_shown(&s, id, later, &label);
        }

        let mut s = large_line_waiting_for_its_copy(id, base, peak);
        let copy = publish_unbacked_held(&mut s).2;
        pen_at_time(&mut s, 5, PenPhase::Down, [80.0, 400.0], 70_000_000);
        pen_at_time(&mut s, 6, PenPhase::Move, [180.0, 400.0], 80_000_000);
        s.frame(100_000_000, 100_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        assert_shown(&s, id, base, "while the second line is drawn");
        answer_first(&mut s, FirstLine::Stored, Some(copy));
        s.frame(120_000_000, 120_000_000).unwrap();
        assert_shown(&s, id, base, "after the first line is stored");
        pen_at_time(&mut s, 7, PenPhase::Up, [280.0, 400.0], 130_000_000);
        run_frames(&mut s, 140_000_000);
        assert_line(&s, id, base, "second line");
        assert_shown(&s, id, base, "second line");
    }
}

fn dab_sample_diameter(dabs: &[layer_render::Dab], frac: f32) -> f32 {
    let (x0, x1) = (dabs.first().unwrap().center.x, dabs.last().unwrap().center.x);
    let x = x0 + (x1 - x0) * frac;
    dabs.iter().min_by(|a, b| (a.center.x - x).abs().total_cmp(&(b.center.x - x).abs())).unwrap().radii[0] * 2.0
}

fn dab_sample_flow(dabs: &[layer_render::Dab], frac: f32) -> f32 {
    let (x0, x1) = (dabs.first().unwrap().center.x, dabs.last().unwrap().center.x);
    let x = x0 + (x1 - x0) * frac;
    dabs.iter().min_by(|a, b| (a.center.x - x).abs().total_cmp(&(b.center.x - x).abs())).unwrap().flow
}

#[test]
fn edit_last_stroke_held_thumb_after_lift_keeps_setting_and_leaves_end_value_for_fresh_edits() {
    for transparent in [false, true] {
        for after_pub in [false, true] {
            let label = format!("transparent={transparent} after_pub={after_pub}");
            let setup = || {
                let mut s = make_even_pen_session(false);
                s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
                if transparent {
                    invoke(&mut s, CommandId::EditLastStroke);
                    s.dispatch(UiAction::SetBrushSize { value: 60.0 }).unwrap();
                    pen_at_time(&mut s, 1, PenPhase::Down, [40.0, 200.0], 1_000_000);
                    pen_at_time(&mut s, 2, PenPhase::Move, [360.0, 200.0], 2_000_000);
                    pen_at_time(&mut s, 3, PenPhase::Up, [360.0, 200.0], 3_000_000);
                    live_frame(&mut s, 5_000_000);
                    live_frame(&mut s, 6_000_000);
                    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
                    s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
                    invoke(&mut s, CommandId::EditLastStroke);
                }
                s.brush_history = Default::default();
                press_setting(&mut s, 300, "size");
                pen_at_time(&mut s, 10, PenPhase::Down, [60.0, 200.0], 10_000_000);
                pen_at_time(&mut s, 11, PenPhase::Move, [140.0, 200.0], 20_000_000);
                move_setting(&mut s, 300, "size", 24.0);
                pen_at_time(&mut s, 12, PenPhase::Move, [200.0, 200.0], 30_000_000);
                pen_at_time(&mut s, 13, PenPhase::Move, [240.0, 200.0], 35_000_000);
                move_setting(&mut s, 300, "size", 8.0);
                pen_at_time(&mut s, 14, PenPhase::Move, [320.0, 200.0], 40_000_000);
                pen_at_time(&mut s, 15, PenPhase::Up, [340.0, 200.0], 50_000_000);
                if after_pub {
                    live_frame(&mut s, 70_000_000);
                    live_frame(&mut s, 86_000_000);
                }
                let settles = s.engine.backend().live_settle_submits;
                move_setting(&mut s, 300, "size", 12.0);
                release_setting(&mut s, 300, "size", Some(12.0));
                live_frame(&mut s, 110_000_000);
                live_frame(&mut s, 126_000_000);
                assert_eq!(s.engine.backend().live_settle_submits, settles, "{label}: moving held thumb leaves line alone");
                assert_shown(&s, "size", 12.0, &label);
                assert_line(&s, "size", 8.0, &label);
                s
            };

            let mut next_run = setup();
            next_run.engine.backend_mut().recorded_dabs.clear();
            pen_at_time(&mut next_run, 20, PenPhase::Down, [60.0, 320.0], 200_000_000);
            pen_at_time(&mut next_run, 21, PenPhase::Move, [200.0, 320.0], 210_000_000);
            pen_at_time(&mut next_run, 22, PenPhase::Up, [260.0, 320.0], 220_000_000);
            live_frame(&mut next_run, 240_000_000);
            let next_dabs = &next_run.engine.backend().recorded_dabs;
            assert!((dab_sample_diameter(next_dabs, 0.05) - 12.0).abs() < 0.6, "{label}: next Down uses 12");
            assert!((dab_sample_diameter(next_dabs, 0.95) - 12.0).abs() < 0.6, "{label}: next stroke ends at 12");

            let mut edit_run = setup();
            press_setting(&mut edit_run, 301, "size");
            release_setting(&mut edit_run, 301, "size", Some(18.0));
            edit_run.engine.backend_mut().recorded_dabs.clear();
            drain_live_settle(&mut edit_run, 200_000_000);
            let d18 = edit_run.engine.backend().recorded_dabs.clone();
            let (a18, m18, b18) = (dab_sample_diameter(&d18, 0.05), dab_sample_diameter(&d18, 0.55), dab_sample_diameter(&d18, 0.95));
            assert!((a18 - 18.0).abs() < 0.8 && (m18 - 54.0).abs() < 1.2 && (b18 - 18.0).abs() < 0.8,
                "{label}: fresh 18 gives 18->54->18, got ({a18}, {m18}, {b18})");

            press_setting(&mut edit_run, 302, "size");
            release_setting(&mut edit_run, 302, "size", Some(8.0));
            edit_run.engine.backend_mut().recorded_dabs.clear();
            drain_live_settle(&mut edit_run, 320_000_000);
            let d8 = edit_run.engine.backend().recorded_dabs.clone();
            let (a8, m8, b8) = (dab_sample_diameter(&d8, 0.05), dab_sample_diameter(&d8, 0.55), dab_sample_diameter(&d8, 0.95));
            assert!((a8 - 8.0).abs() < 0.6 && (m8 - 24.0).abs() < 0.8 && (b8 - 8.0).abs() < 0.6,
                "{label}: return to 8 restores 8->24->8, got ({a8}, {m8}, {b8})");
        }
    }
}

#[test]
fn edit_last_stroke_held_thumb_cancel_and_explicit_drawing_only_return() {
    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        press_setting(&mut s, 310, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
        move_setting(&mut s, 310, "size", 24.0);
        pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        let settles = s.engine.backend().live_settle_submits;
        assert!(s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(310))).unwrap().control_admitted);
        live_frame(&mut s, 92_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles);
        assert_shown(&s, "size", 8.0, "post-Up cancel restores setting to 8");
        assert_line(&s, "size", 24.0, "post-Up cancel leaves 8->24 drawn");

        press_setting(&mut s, 311, "size");
        release_setting(&mut s, 311, "size", Some(12.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 140_000_000);
        let d12 = &s.engine.backend().recorded_dabs;
        let (a12, b12) = (dab_sample_diameter(d12, 0.05), dab_sample_diameter(d12, 0.95));
        assert!((a12 - 4.0).abs() < 0.6 && (b12 - 12.0).abs() < 0.6, "fresh 12 gives 4->12, got ({a12}, {b12})");
    }

    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        press_setting(&mut s, 312, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
        move_setting(&mut s, 312, "size", 24.0);
        pen_at_time(&mut s, 3, PenPhase::Move, [240.0, 200.0], 30_000_000);
        assert!(s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(312))).unwrap().control_admitted);
        pen_at_time(&mut s, 4, PenPhase::Move, [300.0, 200.0], 40_000_000);
        pen_at_time(&mut s, 5, PenPhase::Up, [320.0, 200.0], 50_000_000);
        live_frame(&mut s, 70_000_000);
        live_frame(&mut s, 86_000_000);
        assert_shown(&s, "size", 8.0, "pre-Up cancel restores 8");
        assert_line(&s, "size", 8.0, "pre-Up cancel gives ordered Up 8");
    }

    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        press_setting(&mut s, 313, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [140.0, 200.0], 20_000_000);
        move_setting(&mut s, 313, "size", 24.0);
        pen_at_time(&mut s, 3, PenPhase::Move, [220.0, 200.0], 30_000_000);
        move_setting(&mut s, 313, "size", 8.0);
        pen_at_time(&mut s, 4, PenPhase::Move, [300.0, 200.0], 40_000_000);
        pen_at_time(&mut s, 5, PenPhase::Up, [340.0, 200.0], 50_000_000);
        live_frame(&mut s, 70_000_000);
        live_frame(&mut s, 86_000_000);
        move_setting(&mut s, 313, "size", 12.0);
        release_setting(&mut s, 313, "size", Some(12.0));
        live_frame(&mut s, 102_000_000);
        s.brush_history = Default::default();
        let settles = s.engine.backend().live_settle_submits;

        press_setting(&mut s, 314, "size");
        move_setting(&mut s, 314, "size", 20.0);
        move_setting(&mut s, 314, "size", 12.0);
        release_setting(&mut s, 314, "size", Some(12.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 160_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles + 1);
        assert!(!s.brush_history.can(false), "explicit 12 is drawing-only");
        let d12 = &s.engine.backend().recorded_dabs;
        let (a12, m12, b12) = (dab_sample_diameter(d12, 0.05), dab_sample_diameter(d12, 0.55), dab_sample_diameter(d12, 0.95));
        assert!((a12 - 12.0).abs() < 0.8 && (m12 - 36.0).abs() < 1.0 && (b12 - 12.0).abs() < 0.8,
            "explicit 12 gives 12->36->12, got ({a12}, {m12}, {b12})");
    }
}

#[test]
fn edit_last_stroke_flow_piecewise_map_recovers_after_clipping_and_matches_next_line() {
    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        press_setting(&mut s, 320, "flow");
        pen_at_time(&mut s, 1, PenPhase::Down, [100.0, 400.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [260.0, 400.0], 20_000_000);
        move_setting(&mut s, 320, "flow", 0.7);
        pen_at_time(&mut s, 3, PenPhase::Move, [300.0, 400.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Move, [520.0, 400.0], 40_000_000);
        move_setting(&mut s, 320, "flow", 0.4);
        pen_at_time(&mut s, 5, PenPhase::Move, [560.0, 400.0], 50_000_000);
        pen_at_time(&mut s, 6, PenPhase::Move, [780.0, 400.0], 60_000_000);
        pen_at_time(&mut s, 7, PenPhase::Up, [800.0, 400.0], 70_000_000);
        release_setting(&mut s, 320, "flow", Some(0.4));
        live_frame(&mut s, 90_000_000);
        live_frame(&mut s, 106_000_000);

        for (idx, (req, exp)) in [(0.7, [1.0, 0.85, 0.7]), (1.0, [1.0, 1.0, 1.0]), (0.4, [1.0, 0.7, 0.4])].into_iter().enumerate() {
            press_setting(&mut s, 321 + idx as u64, "flow");
            release_setting(&mut s, 321 + idx as u64, "flow", Some(req));
            s.engine.backend_mut().recorded_dabs.clear();
            drain_live_settle(&mut s, 160_000_000 + idx as u64 * 120_000_000);
            let dabs = &s.engine.backend().recorded_dabs;
            let (f0, f1, f2) = (dab_sample_flow(dabs, 0.05), dab_sample_flow(dabs, 0.50), dab_sample_flow(dabs, 0.95));
            assert!((f0 - exp[0]).abs() < 1e-2 && (f1 - exp[1]).abs() < 1e-2 && (f2 - exp[2]).abs() < 1e-2,
                "req={req}: got ({f0}, {f1}, {f2}) expected {exp:?}");
        }
    }

    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        press_setting(&mut s, 330, "flow");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
        move_setting(&mut s, 330, "flow", 0.41);
        pen_at_time(&mut s, 3, PenPhase::Move, [260.0, 200.0], 30_000_000);
        pen_at_time(&mut s, 4, PenPhase::Up, [300.0, 200.0], 40_000_000);
        release_setting(&mut s, 330, "flow", Some(0.41));
        live_frame(&mut s, 60_000_000);
        live_frame(&mut s, 76_000_000);
        press_setting(&mut s, 331, "flow");
        release_setting(&mut s, 331, "flow", Some(0.20));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 120_000_000);
        let dabs = &s.engine.backend().recorded_dabs;
        let expected_start = 0.20 / 0.41;
        assert!((dab_sample_flow(dabs, 0.05) - expected_start).abs() < 1e-2, "100->48.78%, got {}", dab_sample_flow(dabs, 0.05));
        assert!((dab_sample_flow(dabs, 0.95) - 0.20).abs() < 1e-2, "41->20%, got {}", dab_sample_flow(dabs, 0.95));

        s.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut s, 10, PenPhase::Down, [60.0, 320.0], 200_000_000);
        pen_at_time(&mut s, 11, PenPhase::Move, [180.0, 320.0], 210_000_000);
        pen_at_time(&mut s, 12, PenPhase::Up, [220.0, 320.0], 220_000_000);
        live_frame(&mut s, 240_000_000);
        assert!((dab_sample_flow(&s.engine.backend().recorded_dabs, 0.05) - 0.20).abs() < 1e-2, "next line starts at 20%");
    }
}

#[test]
fn edit_last_stroke_refusal_retry_borrowed_eraser_late_up_and_hog_flat_end_value() {
    let gpen = DefaultBrushPreset::GPen as u32;

    {
        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        press_setting(&mut s, 400, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [140.0, 200.0], 20_000_000);
        move_setting(&mut s, 400, "size", 24.0);
        pen_at_time(&mut s, 3, PenPhase::Move, [220.0, 200.0], 30_000_000);
        move_setting(&mut s, 400, "size", 8.0);
        pen_at_time(&mut s, 4, PenPhase::Move, [300.0, 200.0], 40_000_000);
        pen_at_time(&mut s, 5, PenPhase::Up, [340.0, 200.0], 50_000_000);
        release_setting(&mut s, 400, "size", Some(8.0));
        live_frame(&mut s, 70_000_000);
        live_frame(&mut s, 86_000_000);

        s.engine.backend_mut().hold_captures = true;
        press_setting(&mut s, 401, "size");
        release_setting(&mut s, 401, "size", Some(24.0));
        let now = run_until_settle_is_held(&mut s, 120_000_000);
        answer_held_settle(&mut s, false);
        drain_live_settle(&mut s, now);
        assert_shown(&s, "size", 24.0, "refusal keeps 24 visible");
        assert_line(&s, "size", 8.0, "refusal keeps 8 drawn");

        s.brush_history = Default::default();
        let settles = s.engine.backend().live_settle_submits;
        press_setting(&mut s, 402, "size");
        move_setting(&mut s, 402, "size", 30.0);
        move_setting(&mut s, 402, "size", 24.0);
        release_setting(&mut s, 402, "size", Some(24.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, now + 120_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles + 1);
        assert!(!s.brush_history.can(false), "retrying 24 after refusal is drawing-only");
        let d24 = &s.engine.backend().recorded_dabs;
        let (a24, m24, b24) = (dab_sample_diameter(d24, 0.05), dab_sample_diameter(d24, 0.55), dab_sample_diameter(d24, 0.95));
        assert!((a24 - 24.0).abs() < 0.8 && (m24 - 72.0).abs() < 1.2 && (b24 - 24.0).abs() < 0.8,
            "retry 24 gives 24->72->24, got ({a24}, {m24}, {b24})");
    }

    {
        let make_borrowed_eraser = || {
            let mut s = session(Platform::Gtk);
            s.select_brush_preserving_recent(gpen, false).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 12.0 }).unwrap();
            s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
            invoke(&mut s, CommandId::Eraser);
            s.select_brush_preserving_recent(gpen, true).unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            invoke(&mut s, CommandId::EditLastStroke);
            s.brush_history = Default::default();
            press_setting(&mut s, 410, "size");
            pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
            pen_at_time(&mut s, 2, PenPhase::Move, [160.0, 200.0], 20_000_000);
            move_setting(&mut s, 410, "size", 16.0);
            pen_at_time(&mut s, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
            pen_at_time(&mut s, 4, PenPhase::Up, [320.0, 200.0], 40_000_000);
            live_frame(&mut s, 60_000_000);
            live_frame(&mut s, 76_000_000);
            move_setting(&mut s, 410, "size", 24.0);
            release_setting(&mut s, 410, "size", Some(24.0));
            live_frame(&mut s, 92_000_000);
            s.brush_history = Default::default();
            assert_shown(&s, "size", 24.0, "borrowed eraser held to 24");
            assert_line(&s, "size", 16.0, "borrowed eraser ended at 16");
            s
        };

        let mut s_next_er = make_borrowed_eraser();
        s_next_er.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut s_next_er, 20, PenPhase::Down, [60.0, 320.0], 200_000_000);
        pen_at_time(&mut s_next_er, 21, PenPhase::Move, [200.0, 320.0], 210_000_000);
        pen_at_time(&mut s_next_er, 22, PenPhase::Up, [260.0, 320.0], 220_000_000);
        live_frame(&mut s_next_er, 240_000_000);
        assert!((dab_sample_diameter(&s_next_er.engine.backend().recorded_dabs, 0.05) - 24.0).abs() < 0.8, "untouched next eraser starts at 24");

        let mut s = make_borrowed_eraser();
        let blank_cp = {
            let mut tmp = make_borrowed_eraser();
            invoke(&mut tmp, CommandId::Undo);
            tmp.engine.checkpoint()
        };
        press_setting(&mut s, 411, "size");
        release_setting(&mut s, 411, "size", Some(36.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 140_000_000);
        let d36 = &s.engine.backend().recorded_dabs;
        assert!((dab_sample_diameter(d36, 0.05) - 108.0).abs() < 1.5 && (dab_sample_diameter(d36, 0.95) - 36.0).abs() < 0.8,
            "borrowed eraser 36 gives 108->36, got ({}, {})", dab_sample_diameter(d36, 0.05), dab_sample_diameter(d36, 0.95));

        s.engine.backend_mut().recorded_dabs.clear();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        drain_live_settle(&mut s, 220_000_000);
        let d24 = &s.engine.backend().recorded_dabs;
        assert!((dab_sample_diameter(d24, 0.05) - 72.0).abs() < 1.2 && (dab_sample_diameter(d24, 0.95) - 24.0).abs() < 0.8,
            "borrowed eraser Undo gives 72->24, got ({}, {})", dab_sample_diameter(d24, 0.05), dab_sample_diameter(d24, 0.95));

        s.engine.backend_mut().recorded_dabs.clear();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
        drain_live_settle(&mut s, 300_000_000);
        let d36b = &s.engine.backend().recorded_dabs;
        assert!((dab_sample_diameter(d36b, 0.05) - 108.0).abs() < 1.5 && (dab_sample_diameter(d36b, 0.95) - 36.0).abs() < 0.8);

        let settles_cancel = s.engine.backend().live_settle_submits;
        press_setting(&mut s, 412, "size");
        move_setting(&mut s, 412, "size", 60.0);
        live_frame(&mut s, 340_000_000);
        assert!(s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(412))).unwrap().control_admitted);
        drain_live_settle(&mut s, 360_000_000);
        assert_eq!(s.engine.backend().live_settle_submits, settles_cancel);
        assert_shown(&s, "size", 36.0, "cancel restores 36");
        assert_line(&s, "size", 36.0, "cancel keeps 36 drawn");

        s.engine.backend_mut().recorded_dabs.clear();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
        drain_live_settle(&mut s, 420_000_000);
        let d18 = &s.engine.backend().recorded_dabs;
        assert!((dab_sample_diameter(d18, 0.05) - 54.0).abs() < 1.0 && (dab_sample_diameter(d18, 0.95) - 18.0).abs() < 0.8,
            "borrowed eraser Reset gives 54->18, got ({}, {})", dab_sample_diameter(d18, 0.05), dab_sample_diameter(d18, 0.95));
        assert!((s.tools.brush_in_for(gpen, layer_core::color::RgbSpace::Srgb, false).unwrap().diameter - 12.0).abs() < 1e-3, "pen stays 12");

        let cp_final = s.engine.checkpoint();
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.checkpoint(), blank_cp);
        assert_shown(&s, "size", 18.0, "drawing Undo leaves eraser at 18");
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.checkpoint(), cp_final);
        assert_shown(&s, "size", 18.0, "drawing Redo leaves eraser at 18");

        s.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut s, 30, PenPhase::Down, [60.0, 340.0], 500_000_000);
        pen_at_time(&mut s, 31, PenPhase::Move, [200.0, 340.0], 510_000_000);
        pen_at_time(&mut s, 32, PenPhase::Up, [260.0, 340.0], 520_000_000);
        live_frame(&mut s, 540_000_000);
        assert!((dab_sample_diameter(&s.engine.backend().recorded_dabs, 0.05) - 18.0).abs() < 0.8, "next eraser stroke uses 18");

        invoke(&mut s, CommandId::DrawingBrush);
        assert_eq!(s.state.brush.preset, gpen);
        assert!(!s.is_erasing());
        s.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut s, 40, PenPhase::Down, [60.0, 400.0], 600_000_000);
        pen_at_time(&mut s, 41, PenPhase::Move, [200.0, 400.0], 610_000_000);
        pen_at_time(&mut s, 42, PenPhase::Up, [260.0, 400.0], 620_000_000);
        live_frame(&mut s, 640_000_000);
        assert!((dab_sample_diameter(&s.engine.backend().recorded_dabs, 0.05) - 12.0).abs() < 0.8, "next pen stroke uses 12");
    }

    {
        let mut base = make_even_pen_session(false);
        base.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        base.engine.backend_mut().recorded_dabs.clear();
        pen_at_time(&mut base, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut base, 2, PenPhase::Move, [220.0, 200.0], 20_000_000);
        pen_at_time(&mut base, 3, PenPhase::Up, [220.0, 200.0], 30_000_000);
        live_frame(&mut base, 50_000_000);
        live_frame(&mut base, 66_000_000);
        let base_dabs = base.engine.backend().recorded_dabs.clone();

        let mut s = make_even_pen_session(false);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.engine.backend_mut().recorded_dabs.clear();
        press_setting(&mut s, 420, "size");
        pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [220.0, 200.0], 20_000_000);
        move_setting(&mut s, 420, "size", 12.0);
        pen_at_time(&mut s, 3, PenPhase::Up, [220.0, 200.0], 30_000_000);
        release_setting(&mut s, 420, "size", Some(12.0));
        live_frame(&mut s, 50_000_000);
        live_frame(&mut s, 66_000_000);
        assert_eq!(s.engine.backend().recorded_dabs, base_dabs, "late Up adds no new print");
        assert_line(&s, "size", 12.0, "late Up sets reference to 12");
        assert_shown(&s, "size", 12.0, "late Up shows 12");

        press_setting(&mut s, 421, "size");
        release_setting(&mut s, 421, "size", Some(18.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, 120_000_000);
        let d18 = &s.engine.backend().recorded_dabs;
        assert!((dab_sample_diameter(d18, 0.05) - 12.0).abs() < 0.6 && (dab_sample_diameter(d18, 0.95) - 12.0).abs() < 0.6,
            "late Up 12 on constant 8 requested at 18 gives 12");
    }

    {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::HogFlat as u32).unwrap();
        let _ = s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 });
        s.dispatch(UiAction::SetBrushSize { value: 16.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 0.6 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        press_setting(&mut s, 430, "flow");
        pen_at_time(&mut s, 1, PenPhase::Down, [40.0, 200.0], 10_000_000);
        pen_at_time(&mut s, 2, PenPhase::Move, [80.0, 200.0], 20_000_000);
        move_setting(&mut s, 430, "flow", 0.8);
        pen_at_time(&mut s, 3, PenPhase::Move, [140.0, 200.0], 25_000_000);
        pen_at_time(&mut s, 4, PenPhase::Move, [200.0, 200.0], 30_000_000);
        move_setting(&mut s, 430, "flow", 0.0);
        pen_at_time(&mut s, 5, PenPhase::Move, [210.0, 200.0], 40_000_000);
        move_setting(&mut s, 430, "flow", 0.7);
        pen_at_time(&mut s, 6, PenPhase::Move, [280.0, 200.0], 50_000_000);
        pen_at_time(&mut s, 7, PenPhase::Up, [320.0, 200.0], 60_000_000);
        let mut now = 80_000_000;
        for _ in 0..16 {
            live_frame(&mut s, now);
            now += 16_000_000;
            if matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }) { break; }
        }
        assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
        move_setting(&mut s, 430, "flow", 0.6);
        release_setting(&mut s, 430, "flow", Some(0.6));
        live_frame(&mut s, now);
        assert_shown(&s, "flow", 0.6, "Hog Flat slider stays at 60%");
        assert_line(&s, "flow", 0.7, "Hog Flat line ended at 70%");

        assert_eq!(
            s.engine.settle_last_stroke(layer_engine::LiveBrushEdit::ink_color(false, [0.1, 0.2, 0.9])),
            layer_engine::LiveEditSubmitResult::Accepted,
        );
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, now + 40_000_000);
        let recolor_main: Vec<_> = s.engine.backend().recorded_dabs.iter().filter(|d| !d.is_second_tip()).collect();
        assert!(recolor_main.iter().any(|d| d.live.run_start), "recolor preserves zero gap");
        let rec_peak = recolor_main.iter().filter_map(|d| d.live.base_strength()).fold(0.0_f32, f32::max);
        let rec_end = recolor_main.last().unwrap().live.base_strength().unwrap();
        assert!((rec_peak - 0.8).abs() < 1e-3 && (rec_end - 0.7).abs() < 1e-3, "recolor preserves 80% span and 70% end, got peak={rec_peak} end={rec_end}");
        assert_shown(&s, "flow", 0.6, "recolor leaves Strength slider at 60%");

        press_setting(&mut s, 431, "size");
        release_setting(&mut s, 431, "size", Some(32.0));
        s.engine.backend_mut().recorded_dabs.clear();
        drain_live_settle(&mut s, now + 200_000_000);
        let size_main: Vec<_> = s.engine.backend().recorded_dabs.iter().filter(|d| !d.is_second_tip()).collect();
        assert!(size_main.iter().any(|d| d.live.run_start), "Size edit preserves zero gap");
        let sz_peak = size_main.iter().filter_map(|d| d.live.base_strength()).fold(0.0_f32, f32::max);
        let sz_end = size_main.last().unwrap().live.base_strength().unwrap();
        assert!((sz_peak - 0.8).abs() < 1e-3 && (sz_end - 0.7).abs() < 1e-3, "Size edit preserves 80% span and 70% end, got peak={sz_peak} end={sz_end}");
        assert_shown(&s, "flow", 0.6, "Size edit leaves Strength slider at 60%");
    }
}

#[test]
fn edit_last_stroke_cutoff_strength_waits_for_next_stroke_and_fresh_edit_scales() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Airbrush as u32).unwrap();
    let _ = s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 });
    let _ = s.dispatch(UiAction::SetToolSetting { id: "flow@pressure".into(), value: 0.0 });
    let _ = s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 });
    s.dispatch(UiAction::SetToolSetting { id: "overlap".into(), value: 1.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "alpha_threshold".into(), value: 0.3 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "timed_emission".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    assert!(s.engine.configured_brush().has_strength_scaled_cutoff());

    s.engine.backend_mut().recorded_dabs.clear();
    press_setting(&mut s, 500, "flow");
    pen_at_time(&mut s, 1, PenPhase::Down, [60.0, 200.0], 10_000_000);
    move_setting(&mut s, 500, "flow", 0.5);
    pen_at_time(&mut s, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
    pen_at_time(&mut s, 3, PenPhase::Up, [260.0, 200.0], 30_000_000);
    live_frame(&mut s, 50_000_000);
    live_frame(&mut s, 66_000_000);
    let orig_dabs = s.engine.backend().recorded_dabs.clone();
    assert!(!orig_dabs.is_empty());
    assert!(orig_dabs.iter().all(|d| (d.flow - 1.0).abs() < 1e-3), "painted at 100%");
    release_setting(&mut s, 500, "flow", Some(0.5));
    live_frame(&mut s, 82_000_000);
    assert_shown(&s, "flow", 0.5, "slider shows 50% after lift");
    assert_line(&s, "flow", 1.0, "line keeps 100% end flow");

    press_setting(&mut s, 501, "flow");
    move_setting(&mut s, 501, "flow", 0.75);
    release_setting(&mut s, 501, "flow", Some(0.75));
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 120_000_000);
    let d75 = s.engine.backend().recorded_dabs.clone();
    assert!(!d75.is_empty());
    assert!(d75.iter().all(|d| (d.flow - 0.75).abs() < 1e-3), "fresh 75% scales whole line to 75%");
    assert_shown(&s, "flow", 0.75, "slider shows 75%");

    press_setting(&mut s, 502, "flow");
    move_setting(&mut s, 502, "flow", 1.0);
    release_setting(&mut s, 502, "flow", Some(1.0));
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 260_000_000);
    assert_eq!(s.engine.backend().recorded_dabs, orig_dabs, "returning to 100% restores original dabs");
}

#[test]
fn edit_last_stroke_hardness_variation_overrides_reset_cancel_mixed_and_deferred() {
    use layer_core::{StrokeInk, StrokeInkTip};

    let draw_varying = |s: &mut UiSession<Recorder>, base_seq: u64, t0: u64| {
        let down = StrokeInk::from_brush(s.engine.configured_brush());
        let mk = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ts: u64| PenEvent {
            device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: s.state.camera.revision,
            surface_position: Point { x: pos[0], y: pos[1] }, pressure: 1.0,
            tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
            tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.engine.backend_mut().recorded_dabs.clear();
        let d0 = mk(s, base_seq, PenPhase::Down, [80.0, 200.0], t0);
        s.pen(d0);
        let m1 = mk(s, base_seq + 1, PenPhase::Move, [180.0, 200.0], t0 + 10_000_000);
        s.pen(m1);
        s.engine.queue_ink_change(m1, StrokeInk { tip: StrokeInkTip::with_hardness(0.1), ..down });
        let m1b = mk(s, base_seq + 2, PenPhase::Move, [240.0, 200.0], t0 + 20_000_000);
        s.pen(m1b);
        s.engine.queue_ink_change(m1b, StrokeInk { tip: StrokeInkTip::with_hardness(0.1), ..down });
        let m2 = mk(s, base_seq + 3, PenPhase::Move, [300.0, 200.0], t0 + 30_000_000);
        s.pen(m2);
        s.engine.queue_ink_change(m2, StrokeInk { tip: StrokeInkTip::with_hardness(1.0), ..down });
        let u3 = mk(s, base_seq + 4, PenPhase::Up, [360.0, 200.0], t0 + 40_000_000);
        s.pen(u3);
        live_frame(s, t0 + 60_000_000);
        live_frame(s, t0 + 76_000_000);
    };

    let mut s = make_even_pen_session(false);
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    let default_h = s.engine.configured_brush().hardness;
    draw_varying(&mut s, 1, 10_000_000);
    let orig = s.engine.backend().recorded_dabs.clone();
    assert!(orig.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3) && (orig.last().unwrap().hardness - 1.0).abs() < 1e-3);
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS));

    press_setting(&mut s, 601, "size");
    move_setting(&mut s, 601, "size", 36.0);
    release_setting(&mut s, 601, "size", Some(36.0));
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 120_000_000);
    let sized = s.engine.backend().recorded_dabs.clone();
    assert!(sized.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3) && sized.iter().any(|d| (d.radii[0] * 2.0 - 36.0).abs() < 1.0), "Size alone preserves hardness variation");

    s.engine.backend_mut().recorded_dabs.clear();
    s.engine.settle_last_stroke(layer_engine::LiveBrushEdit::ink_color(false, [0.1, 0.2, 0.9]));
    drain_live_settle(&mut s, 200_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3), "wheel InkColor preserves hardness variation");

    let settles_before_click = s.engine.backend().live_settle_submits;
    press_setting(&mut s, 602, "hardness");
    release_setting(&mut s, 602, "hardness", None);
    drain_live_settle(&mut s, 260_000_000);
    assert_eq!(s.engine.backend().live_settle_submits, settles_before_click, "click without value keeps variation");

    press_setting(&mut s, 603, "hardness");
    move_setting(&mut s, 603, "hardness", 0.4);
    live_frame(&mut s, 280_000_000);
    s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(603))).unwrap();
    live_frame(&mut s, 300_000_000);
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS), "Cancel preview preserves varying bits");

    s.engine.backend_mut().hold_captures = true;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "hardness".into() } }).unwrap();
    let now = run_until_settle_is_held(&mut s, 340_000_000);
    answer_held_settle(&mut s, false);
    drain_live_settle(&mut s, now);
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS), "refused Reset preserves varying bits");

    let history_before = s.brush_history.latest_step_id();
    s.engine.backend_mut().recorded_dabs.clear();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "hardness".into() } }).unwrap();
    drain_live_settle(&mut s, now + 120_000_000);
    let after_reset = s.engine.backend().recorded_dabs.clone();
    assert!(!after_reset.is_empty() && after_reset.iter().all(|d| (d.hardness - default_h).abs() < 1e-4), "Reset flattens varying hardness to default");
    assert_eq!(s.brush_history.latest_step_id(), history_before, "Reset at preset default adds no brush history");
    assert_eq!(s.engine.live_edit_varying_tip_mask(), 0);

    s.engine.backend_mut().recorded_dabs.clear();
    s.engine.settle_last_stroke(layer_engine::LiveBrushEdit::ink_color(false, [0.9, 0.2, 0.1]));
    drain_live_settle(&mut s, now + 220_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - default_h).abs() < 1e-4), "recolor after Reset keeps flattened hardness");

    let mut s2 = make_even_pen_session(false);
    s2.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    let default_h2 = s2.engine.configured_brush().hardness;
    draw_varying(&mut s2, 10, 10_000_000);
    let h_step = s2.brush_history.latest_step_id();
    press_setting(&mut s2, 701, "hardness");
    release_setting(&mut s2, 701, "hardness", Some(default_h2));
    s2.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s2, 120_000_000);
    assert!(s2.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - default_h2).abs() < 1e-4), "explicit equal value flattens varying hardness");
    assert_eq!(s2.brush_history.latest_step_id(), h_step, "explicit equal value writes no preset history");

    let mut s3 = make_even_pen_session(false);
    s3.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    draw_varying(&mut s3, 20, 10_000_000);
    press_setting(&mut s3, 710, "hardness");
    move_setting(&mut s3, 710, "hardness", 0.35);
    release_setting(&mut s3, 710, "hardness", Some(0.35));
    drain_live_settle(&mut s3, 120_000_000);
    press_setting(&mut s3, 711, "size");
    move_setting(&mut s3, 711, "size", 28.0);
    release_setting(&mut s3, 711, "size", Some(28.0));
    s3.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s3, 220_000_000);
    assert!(s3.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - 0.35).abs() < 1e-4), "Hardness then Size keeps accepted Hardness override");

    let mut s4 = make_even_pen_session(false);
    s4.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    draw_varying(&mut s4, 30, 10_000_000);
    s4.engine.backend_mut().recorded_dabs.clear();
    s4.on_live_brush_settings_and_curves_edited(vec![("size".into(), 30.0), ("hardness".into(), 0.5)], None, Vec::new());
    assert_eq!(s4.live_edit_requested_value("size"), Some(30.0), "mixed Size+Hardness preserves Size hint");
    drain_live_settle(&mut s4, 120_000_000);
    assert!(s4.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - 0.5).abs() < 1e-4), "mixed Size+Hardness overrides hardness");

    let mut s5 = make_even_pen_session(false);
    s5.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    draw_varying(&mut s5, 40, 10_000_000);
    s5.engine.backend_mut().recorded_dabs.clear();
    s5.on_live_brush_settings_edited(vec![("opacity".into(), 0.6)], None);
    drain_live_settle(&mut s5, 120_000_000);
    assert!(s5.engine.backend().recorded_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3), "ordinary Apply keeps hardness variation");

    s5.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.5 }).unwrap();
    drain_live_settle(&mut s5, 160_000_000);
    s5.engine.backend_mut().recorded_dabs.clear();
    s5.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    drain_live_settle(&mut s5, 180_000_000);
    assert!(s5.engine.backend().recorded_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3), "unrelated partial Undo keeps hardness variation");
    s5.engine.backend_mut().recorded_dabs.clear();
    s5.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    drain_live_settle(&mut s5, 200_000_000);
    assert!(s5.engine.backend().recorded_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3), "unrelated partial Redo keeps hardness variation");

    s5.engine.backend_mut().recorded_dabs.clear();
    let mut rep_b = s5.engine.configured_brush().clone();
    rep_b.hardness = 0.7;
    s5.engine.settle_last_stroke(layer_engine::LiveBrushEdit::replace(rep_b));
    drain_live_settle(&mut s5, 220_000_000);
    assert!(s5.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - 0.7).abs() < 1e-4), "full Replace replaces hardness variation");

    let mut s6 = make_even_pen_session(false);
    select_dry_paintbrush(&mut s6);
    s6.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    s6.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    s6.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(crate::tool_settings::SECOND_MODE_WASH) }).unwrap();
    draw_varying(&mut s6, 50, 10_000_000);
    s6.engine.backend_mut().recorded_dabs.clear();
    s6.on_live_brush_curve_edited(crate::BrushCurveKey::Input(crate::PenInput::Pressure), vec![[0.0, 0.0], [0.5, 0.7], [1.0, 1.0]], false, 901);
    drain_live_settle(&mut s6, 120_000_000);
    assert!(s6.engine.backend().recorded_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.1).abs() < 1e-3), "curve edit alone keeps hardness variation");

    s6.engine.backend_mut().recorded_dabs.clear();
    s6.on_live_brush_settings_edited(vec![("second_hardness".into(), 0.2)], None);
    drain_live_settle(&mut s6, 220_000_000);
    assert!(s6.engine.backend().recorded_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.1).abs() < 1e-3), "secondary hardness edit keeps primary variation");
    assert!(s6.engine.backend().recorded_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.2).abs() < 1e-3), "secondary hardness edit updates second tip");

    s6.engine.backend_mut().recorded_dabs.clear();
    s6.on_live_brush_settings_and_curves_edited(
        vec![("hardness".into(), 0.4)],
        None,
        vec![crate::BrushCurveKey::Input(crate::PenInput::Pressure)],
    );
    drain_live_settle(&mut s6, 320_000_000);
    assert!(s6.engine.backend().recorded_dabs.iter().filter(|d| !d.is_second_tip()).all(|d| (d.hardness - 0.4).abs() < 1e-4), "curve plus primary tip overrides hardness");

    let mut s7 = make_even_pen_session(false);
    s7.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    draw_varying(&mut s7, 60, 10_000_000);
    s7.engine.backend_mut().hold_captures = true;
    press_setting(&mut s7, 720, "size");
    release_setting(&mut s7, 720, "size", Some(28.0));
    let t_hold = run_until_settle_is_held(&mut s7, 120_000_000);
    press_setting(&mut s7, 721, "hardness");
    move_setting(&mut s7, 721, "hardness", 0.3);
    answer_held_settle(&mut s7, true);
    s7.engine.backend_mut().hold_captures = false;
    s7.engine.backend_mut().recorded_dabs.clear();
    live_frame(&mut s7, t_hold + 16_000_000);
    live_frame(&mut s7, t_hold + 32_000_000);
    assert!(s7.engine.backend().recorded_dabs.iter().all(|d| (d.hardness - 0.3).abs() < 1e-4), "deferred preview carries hardness override");
    s7.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(721))).unwrap();
    live_frame(&mut s7, t_hold + 48_000_000);
    assert_eq!(s7.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS), "canceling deferred preview keeps accepted bits");

    let mk = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ts: u64| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: s.state.camera.revision,
        surface_position: Point { x: pos[0], y: pos[1] }, pressure: 1.0,
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
    };
    let mut sv = make_even_pen_session(false);
    sv.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    let def_h = sv.engine.configured_brush().hardness;
    let down = StrokeInk::from_brush(sv.engine.configured_brush());
    sv.pen(mk(&sv, 1, PenPhase::Down, [80.0, 200.0], 10_000_000));
    let m1 = mk(&sv, 2, PenPhase::Move, [180.0, 200.0], 20_000_000);
    sv.pen(m1);
    sv.engine.queue_ink_change(m1, StrokeInk { tip: StrokeInkTip::with_hardness(0.1), ..down });
    let m2 = mk(&sv, 3, PenPhase::Move, [280.0, 200.0], 30_000_000);
    sv.pen(m2);
    sv.engine.queue_ink_change(m2, StrokeInk { tip: StrokeInkTip::with_hardness(1.0), ..down });
    sv.pen(mk(&sv, 4, PenPhase::Up, [340.0, 200.0], 40_000_000));
    let sv_step = sv.brush_history.latest_step_id();
    sv.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "hardness".into() } }).unwrap();
    live_frame(&mut sv, 60_000_000);
    sv.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut sv, 76_000_000);
    let sv_dabs = sv.engine.backend().recorded_dabs.clone();
    assert_eq!(sv.engine.backend().live_settle_submits, 1, "provisional Reset settles once");
    assert!(!sv_dabs.is_empty() && sv_dabs.iter().all(|d| (d.hardness - def_h).abs() < 1e-4), "provisional Reset right after Up flattens varying line");
    assert_eq!(sv.brush_history.latest_step_id(), sv_step);
    assert_eq!(sv.engine.live_edit_varying_tip_mask(), 0);

    let run_const = |do_reset: bool| {
        let mut sc = make_even_pen_session(false);
        sc.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        let step = sc.brush_history.latest_step_id();
        sc.pen(mk(&sc, 1, PenPhase::Down, [80.0, 200.0], 10_000_000));
        sc.pen(mk(&sc, 2, PenPhase::Move, [180.0, 200.0], 20_000_000));
        sc.pen(mk(&sc, 3, PenPhase::Move, [280.0, 200.0], 30_000_000));
        sc.pen(mk(&sc, 4, PenPhase::Up, [340.0, 200.0], 40_000_000));
        if do_reset {
            sc.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "hardness".into() } }).unwrap();
        }
        live_frame(&mut sc, 60_000_000);
        drain_live_settle(&mut sc, 76_000_000);
        let dabs = sc.engine.backend().recorded_dabs.clone();
        (dabs, sc.engine.configured_brush().hardness, sc.brush_history.latest_step_id() == step, sc.engine.undo_len(), sc.tools.overrides.get(&sc.state.brush.preset).and_then(|m| m.get("hardness")).copied())
    };
    let (base_dabs, base_h, base_hist, base_undo, base_ov) = run_const(false);
    let (rst_dabs, rst_h, rst_hist, rst_undo, rst_ov) = run_const(true);
    assert!(rst_dabs.ends_with(&base_dabs), "provisional Reset on constant line leaves picture identical");
    assert_eq!((rst_h, rst_hist, rst_undo, rst_ov), (base_h, base_hist, base_undo, base_ov), "provisional Reset on constant line leaves preset and Undo history unchanged");
}

#[test]
fn edit_last_stroke_linked_tips_independent_overrides_same_value_redraw_reset_and_undo() {
    use layer_core::{SecondBrushJoin, StrokeInk, StrokeInkTip};

    let mk = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ts: u64| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: s.state.camera.revision,
        surface_position: Point { x: pos[0], y: pos[1] }, pressure: 1.0,
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
    };
    let prop = |d: &layer_render::Dab| d.radii[0].min(d.radii[1]) / d.radii[0].max(d.radii[1]);
    let setup = || {
        let mut s = make_even_pen_session(false);
        select_dry_paintbrush(&mut s);
        s.dispatch(UiAction::SetBrushSize { value: 28.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(SecondBrushJoin::Normal as u8) }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        for id in ["hardness", "roundness"] {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } }).unwrap();
        }
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.6 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_roundness".into(), value: 0.8 }).unwrap();
        live_frame(&mut s, 1_000_000);
        s
    };

    let mut s = setup();
    let down = StrokeInk::from_brush(s.engine.configured_brush());
    let varied = StrokeInk {
        tip: StrokeInkTip::with_hardness(0.15).merge(StrokeInkTip::with_aspect(2.5)),
        linked: StrokeInkTip::with_hardness(0.95).merge(StrokeInkTip::with_aspect(2.5)),
        ..down
    };
    s.pen(mk(&s, 1, PenPhase::Down, [60.0, 180.0], 10_000_000));
    let m1 = mk(&s, 2, PenPhase::Move, [140.0, 180.0], 20_000_000);
    s.pen(m1);
    s.engine.queue_ink_change(m1, varied);
    let m1b = mk(&s, 3, PenPhase::Move, [220.0, 180.0], 30_000_000);
    s.pen(m1b);
    s.engine.queue_ink_change(m1b, varied);
    let m2 = mk(&s, 4, PenPhase::Move, [300.0, 180.0], 40_000_000);
    s.pen(m2);
    s.engine.queue_ink_change(m2, down);
    s.pen(mk(&s, 5, PenPhase::Up, [360.0, 180.0], 50_000_000));
    live_frame(&mut s, 70_000_000);
    live_frame(&mut s, 86_000_000);
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS | StrokeInkTip::ASPECT) * 0x101);

    let sz_ref = test_setting_ref(&mut s, ControlSurface::Toolbar, "size");
    let cid_sz = UiSession::<Recorder>::test_contact_id(801);
    s.dispatch(ControlInput::down(sz_ref, cid_sz, s.state.phone.turn_generation, test_setting_action("size", ContactPhase::Down, 40.0))).unwrap();
    s.dispatch(ControlInput::up(cid_sz, test_setting_action("size", ContactPhase::Up, 40.0))).unwrap();
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 120_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.15).abs() < 1e-3));
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.95).abs() < 1e-3));

    s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.7 }).unwrap();
    drain_live_settle(&mut s, 180_000_000);
    s.engine.backend_mut().recorded_dabs.clear();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    drain_live_settle(&mut s, 220_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.95).abs() < 1e-3), "unrelated edit + Undo keeps child variation");

    let h_bs = test_setting_ref(&mut s, ControlSurface::BrushSettings, "hardness");
    let cid_h = UiSession::<Recorder>::test_contact_id(802);
    s.dispatch(ControlInput::down(h_bs, cid_h, s.state.phone.turn_generation, test_setting_action("hardness", ContactPhase::Down, 0.5))).unwrap();
    s.dispatch(ControlInput::up(cid_h, test_setting_action("hardness", ContactPhase::Up, 0.5))).unwrap();
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 280_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().filter(|d| !d.is_second_tip()).all(|d| (d.hardness - 0.5).abs() < 1e-4), "BrushSettings main hardness flattens main");
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.95).abs() < 1e-3), "BrushSettings main hardness keeps child hardness variation");
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::ASPECT) | (u16::from(StrokeInkTip::HARDNESS | StrokeInkTip::ASPECT) << 8));

    let sr_bs = test_setting_ref(&mut s, ControlSurface::BrushSettings, "second_roundness");
    let cid_sr = UiSession::<Recorder>::test_contact_id(803);
    s.dispatch(ControlInput::down(sr_bs, cid_sr, s.state.phone.turn_generation, test_setting_action("second_roundness", ContactPhase::Down, 0.6))).unwrap();
    s.dispatch(ControlInput::up(cid_sr, test_setting_action("second_roundness", ContactPhase::Up, 0.6))).unwrap();
    s.engine.backend_mut().recorded_dabs.clear();
    drain_live_settle(&mut s, 340_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (prop(d) - 0.6).abs() < 0.05), "BrushSettings second_roundness flattens child");
    assert!(s.engine.backend().recorded_dabs.iter().any(|d| !d.is_second_tip() && prop(d) < 0.45), "BrushSettings second_roundness keeps main roundness variation");
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::ASPECT) | (u16::from(StrokeInkTip::HARDNESS) << 8));

    let h_tb = test_setting_ref(&mut s, ControlSurface::Toolbar, "hardness");
    let cid_ht = UiSession::<Recorder>::test_contact_id(804);
    let hist_before = s.brush_history.latest_step_id();
    s.engine.backend_mut().recorded_dabs.clear();
    s.dispatch(ControlInput::down(h_tb, cid_ht, s.state.phone.turn_generation, test_setting_action("hardness", ContactPhase::Down, 0.5))).unwrap();
    s.dispatch(ControlInput::moved(cid_ht, test_setting_action("hardness", ContactPhase::Move, 0.5))).unwrap();
    live_frame(&mut s, 380_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (d.hardness - 0.6).abs() < 1e-4), "linked Toolbar move at unchanged main value previews flattened child");
    s.engine.backend_mut().recorded_dabs.clear();
    s.dispatch(ControlInput::up(cid_ht, test_setting_action("hardness", ContactPhase::Up, 0.5))).unwrap();
    drain_live_settle(&mut s, 420_000_000);
    assert!(s.engine.backend().recorded_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (d.hardness - 0.6).abs() < 1e-4), "linked Toolbar finish at unchanged main value flattens child");
    assert_eq!(s.brush_history.latest_step_id(), hist_before, "same-value linked finish adds no preset history");
    assert_eq!(s.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::ASPECT));

    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.can_redo());
    invoke(&mut s, CommandId::Redo);

    let mut s_rst = make_even_pen_session(false);
    select_dry_paintbrush(&mut s_rst);
    s_rst.dispatch(UiAction::SetBrushSize { value: 28.0 }).unwrap();
    s_rst.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    s_rst.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(SecondBrushJoin::Normal as u8) }).unwrap();
    live_frame(&mut s_rst, 1_000_000);
    let def_child_h = s_rst.engine.configured_brush().active_second_brush().unwrap().brush.hardness;
    let rdown = StrokeInk::from_brush(s_rst.engine.configured_brush());
    s_rst.pen(mk(&s_rst, 10, PenPhase::Down, [60.0, 180.0], 10_000_000));
    let rm1 = mk(&s_rst, 11, PenPhase::Move, [160.0, 180.0], 20_000_000);
    s_rst.pen(rm1);
    s_rst.engine.queue_ink_change(rm1, StrokeInk { linked: StrokeInkTip::with_hardness(0.1), ..rdown });
    let rm2 = mk(&s_rst, 12, PenPhase::Move, [260.0, 180.0], 30_000_000);
    s_rst.pen(rm2);
    s_rst.engine.queue_ink_change(rm2, rdown);
    s_rst.pen(mk(&s_rst, 13, PenPhase::Up, [340.0, 180.0], 40_000_000));
    live_frame(&mut s_rst, 60_000_000);
    live_frame(&mut s_rst, 76_000_000);
    assert_eq!(s_rst.engine.live_edit_varying_tip_mask(), u16::from(StrokeInkTip::HARDNESS) << 8);
    let rst_hist = s_rst.brush_history.latest_step_id();
    s_rst.engine.backend_mut().recorded_dabs.clear();
    s_rst.dispatch(UiAction::ResetToolSetting { id: "hardness".into() }).unwrap();
    drain_live_settle(&mut s_rst, 120_000_000);
    assert!(s_rst.engine.backend().recorded_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (d.hardness - def_child_h).abs() < 1e-4), "linked Reset at saved defaults flattens varying child");
    assert_eq!(s_rst.brush_history.latest_step_id(), rst_hist, "linked Reset at saved defaults writes no brush history");
    assert_eq!(s_rst.engine.live_edit_varying_tip_mask(), 0);
}
