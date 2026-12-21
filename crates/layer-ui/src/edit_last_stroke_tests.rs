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

    let ctx = web.state.toolbar_context();
    web.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(24.0),
            gesture_id: 1,
        }),
    })
    .unwrap();
    web.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Move,
            value: Some(64.0),
            gesture_id: 1,
        }),
    })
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

    web.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(64.0),
            gesture_id: 1,
        }),
    })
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

    let ctx = web.state.toolbar_context();
    web.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(48.0),
            gesture_id: 7,
        }),
    })
    .unwrap();
    web.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(72.0),
            gesture_id: 7,
        }),
    })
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
    let ctx = s.state.toolbar_context();

    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(initial_size),
            gesture_id: 42,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Move,
            value: Some(54.0),
            gesture_id: 42,
        }),
    })
    .unwrap();
    live_frame(&mut s, 200_000_000);
    assert!(s.engine.backend().live_preview_submits >= 1);
    assert!(!s.brush_history.can(false));

    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(54.0),
            gesture_id: 42,
        }),
    })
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
    let ctx2 = s.state.toolbar_context();
    for (phase, val) in [(ContactPhase::Down, Some(22.0)), (ContactPhase::Move, Some(64.0)), (ContactPhase::Up, Some(64.0))] {
        s.dispatch(UiAction::ToolbarEdit {
            context: ctx2,
            action: Box::new(UiAction::ToolSettingContact {
                id: "size".into(),
                phase,
                value: val,
                gesture_id: 43,
            }),
        })
        .unwrap();
    }
    assert_eq!(s.brush_history.can(false), undo_before_closed_drag);
}

#[test]
fn edit_last_stroke_keeps_each_released_preview_until_its_settled_stroke_is_drawn() {
    use layer_render::LiveEditFrameMode::{Preview, Settle};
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
    let contact = |s: &mut UiSession<Recorder>, gesture_id, id: &str, phase, value| {
        let action = Box::new(UiAction::ToolSettingContact { id: id.into(), phase, value: Some(value), gesture_id });
        s.dispatch(UiAction::ToolbarEdit { context: s.state.toolbar_context(), action }).unwrap();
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

    let phone = |s: &mut UiSession<Recorder>, phase, gesture_id| {
        let control = ToolbarControl::BrushSizeSlider;
        s.dispatch(UiAction::Phone { action: PhoneAction::Slider { control, phase, gesture_id } }).unwrap();
    };
    let size = s.engine.configured_brush().diameter;
    phone(&mut s, ContactPhase::Down, 1000);
    contact(&mut s, 1000, "size", ContactPhase::Down, size);
    contact(&mut s, 1000, "size", ContactPhase::Move, 64.0);
    live_frame(&mut s, 0);
    contact(&mut s, 1000, "size", ContactPhase::Up, 64.0);
    phone(&mut s, ContactPhase::Up, 1000);
    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(settle(&mut s), (Some(Preview), Some(Settle)), "phone slider, then the mode turned off");
    invoke(&mut s, CommandId::EditLastStroke);

    let key = crate::BrushCurveKey::Input(crate::PenInput::Pressure);
    let curve = |s: &mut UiSession<Recorder>, action: fn(u64) -> crate::CurveEditorAction| {
        let epoch = s.brush_settings.as_ref().unwrap().curve_epoch;
        s.dispatch(UiAction::CurveEditor { target: crate::CurveEditorTarget::BrushInput { key }, action: action(epoch) }).unwrap();
    };
    let press = |epoch| curve_contact(epoch, ContactPhase::Down, 25.0);
    let drag = |epoch| curve_contact(epoch, ContactPhase::Move, 15.0);
    let lift = |epoch| curve_contact(epoch, ContactPhase::Up, 15.0);
    let reset = |_| crate::CurveEditorAction::Reset;
    for release in [lift as fn(u64) -> crate::CurveEditorAction, reset] {
        curve(&mut s, press);
        curve(&mut s, drag);
        live_frame(&mut s, 0);
        curve(&mut s, release);
        assert_eq!(settle(&mut s), (Some(Preview), Some(Settle)), "response curve");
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
    crate::CurveEditorAction::Contact { epoch, phase, point: [50.0, y], extent: [100.0, 100.0], pick_radius: None }
}

fn brush_sliders(s: &UiSession<Recorder>) -> Vec<ToolSetting> {
    let rows = s.state.brush_settings.as_ref().unwrap().sections.iter().flat_map(|group| &group.rows).map(|row| &row.setting);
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

    let ctx = s.state.toolbar_context();
    let before_size = s.engine.configured_brush().diameter;
    let before_step = s.brush_history.latest_step_id();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(before_size),
            gesture_id: 99,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Move,
            value: Some(88.0),
            gesture_id: 99,
        }),
    })
    .unwrap();
    live_frame(&mut s, 230_000_000);
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Cancel,
            value: None,
            gesture_id: 99,
        }),
    })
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
fn edit_last_stroke_outline_label_search_alias_and_removed_framing_statuses() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    select_dry_paintbrush(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.pad_hint.as_ref(), "Draw on the canvas to try");
    let bar = view.edit_last_stroke.as_ref().unwrap();
    assert!(!bar.active);
    assert_eq!(bar.label.as_ref(), "Update last stroke");
    assert_eq!(bar.status, None);

    invoke(&mut s, CommandId::EditLastStroke);
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.pad_hint.as_ref(), "Draw on the canvas to try");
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
    assert_eq!(view.pad_hint.as_ref(), "Draw on the canvas to try");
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
        action: BubbleAction::Drag { grab, phase: ContactPhase::Down, position: at, viewport: [1280.0, 800.0], velocity: None },
    })
    .unwrap();
    s.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag { grab, phase: ContactPhase::Up, position: at, viewport: [1280.0, 800.0], velocity: None },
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
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position: start } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position: moved } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Cancel, position: moved } }).unwrap();
    live_frame(&mut s, 280_000_000);
    assert_eq!(s.engine.configured_brush().diameter, before_val);
    assert_eq!(s.engine.backend().live_settle_submits, settles_before_ring);

    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Down, position: start } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Move, position: moved } }).unwrap();
    s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id, phase: ContactPhase::Up, position: moved } }).unwrap();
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
        value: f32::from(layer_core::SecondTipMode::Multiply as u8),
    })
    .unwrap();
    draw_live_stroke(&mut s, 500_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    s.dispatch(UiAction::SetToolSetting {
        id: "second_mode".into(),
        value: f32::from(layer_core::SecondTipMode::Height as u8),
    })
    .unwrap();
    live_frame(&mut s, 540_000_000);
    live_frame(&mut s, 560_000_000);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
    assert_eq!(
        s.engine
            .live_edit_accepted_brush()
            .and_then(|b| b.second_tip.as_ref())
            .map(|st| st.mode),
        Some(layer_core::SecondTipMode::Height),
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
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("size@pressure")))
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
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("size@pressure")))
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
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("opacity@pressure")))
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
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("opacity@pressure")))
        .unwrap();
    assert_eq!(settled_opacity.curve, shared_b_curve);
    assert_ne!(settled_opacity.curve, shared_a_curve);
}

#[test]
fn edit_last_stroke_phone_and_toolbar_cancel_stream_commits_no_settle() {
    let mut s = session(Platform::Gtk);
    select_dry_paintbrush(&mut s);
    draw_live_stroke(&mut s, 10_000_000);
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 60_000_000u64;
    live_frame(&mut s, ts);

    let origin = s.engine.configured_brush().diameter;
    let checkpoint_before = s.engine.checkpoint();
    let settles_before = s.engine.backend().live_settle_submits;
    let ctx = s.state.toolbar_context();
    let gid = 0x03u64 << 56 | 11;

    s.dispatch(UiAction::Phone {
        action: PhoneAction::Slider {
            control: ToolbarControl::BrushSizeSlider,
            phase: ContactPhase::Down,
            gesture_id: gid,
        },
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(origin),
            gesture_id: gid,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Move,
            value: Some(64.0),
            gesture_id: gid,
        }),
    })
    .unwrap();
    ts += 16_000_000;
    live_frame(&mut s, ts);
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Cancel,
            value: Some(origin),
            gesture_id: gid,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::Phone {
        action: PhoneAction::Slider {
            control: ToolbarControl::BrushSizeSlider,
            phase: ContactPhase::Cancel,
            gesture_id: gid,
        },
    })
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
    assert_eq!(s.engine.configured_brush().diameter, origin);

    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        phase: ContactPhase::Up,
        value: Some(55.0),
        gesture_id: gid1,
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        origin,
        "delayed Up from a gesture cancelled by PenDown must not become a discrete edit"
    );

    for (seq, phase, x) in [(101, PenPhase::Move, 210.0), (102, PenPhase::Up, 240.0)] {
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
    live_frame(&mut s, 120_000_000);
    live_frame(&mut s, 140_000_000);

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
    live_frame(&mut s, 160_000_000);
    live_frame(&mut s, 180_000_000);
    assert_eq!(s.engine.live_edit_accepted_brush().map(|b| b.diameter), Some(44.0));
}

#[test]
fn edit_last_stroke_curve_drag_cancels_on_back_to_library_and_pen_down() {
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
    assert_eq!(
        s.engine.configured_brush().mappings,
        committed_mappings,
        "PenDown mid-curve-drag must rebuild committed mappings before snapshotting the stroke"
    );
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
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("size@pressure")))
        .map(|m| m.curve);
    let accepted_curve = accepted2
        .mappings
        .iter()
        .find(|m| crate::BrushCurveKey::of_mapping(m) == Some(crate::BrushCurveKey::Setting("size@pressure")))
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

    let context = s.state.toolbar_context();
    s.dispatch(UiAction::ToolbarEdit {
        context,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(s.engine.configured_brush().diameter),
            gesture_id: 1,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(64.0),
            gesture_id: 1,
        }),
    })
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
        action: BrushSettingsAction::SelectTextureImage { asset: None },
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
    invoke(&mut s, CommandId::EditLastStroke);
    let mut ts = 60_000_000u64;
    live_frame(&mut s, ts);

    let origin = s.engine.configured_brush().diameter;
    let ctx = s.state.toolbar_context();
    let gid_a = 0x03u64 << 56 | 21;
    let gid_b = 0x03u64 << 56 | 22;

    s.dispatch(UiAction::Phone {
        action: PhoneAction::Slider {
            control: ToolbarControl::BrushSizeSlider,
            phase: ContactPhase::Down,
            gesture_id: gid_b,
        },
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Down,
            value: Some(origin),
            gesture_id: gid_b,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Move,
            value: Some(72.0),
            gesture_id: gid_b,
        }),
    })
    .unwrap();
    ts += 16_000_000;
    live_frame(&mut s, ts);

    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Cancel,
            value: Some(origin),
            gesture_id: gid_a,
        }),
    })
    .unwrap();
    s.dispatch(UiAction::Phone {
        action: PhoneAction::Slider {
            control: ToolbarControl::BrushSizeSlider,
            phase: ContactPhase::Cancel,
            gesture_id: gid_a,
        },
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        72.0,
        "stale drag A's paired Cancel actions must not kill active drag B"
    );
    assert!(
        s.state.phone.slider.is_some(),
        "stale drag A's Cancel must not clear active drag B's phone slider capture"
    );

    let mut stale_ctx = ctx;
    stale_ctx.generation = stale_ctx.generation.wrapping_add(1);
    s.dispatch(UiAction::ToolbarEdit {
        context: stale_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Cancel,
            value: Some(origin),
            gesture_id: gid_a,
        }),
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().diameter,
        72.0,
        "a stale toolbar context Cancel must not kill active drag B"
    );

    invoke(&mut s, CommandId::EditLastStroke);
    assert_eq!(s.engine.configured_brush().diameter, origin);
    s.dispatch(UiAction::ToolbarEdit {
        context: ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(72.0),
            gesture_id: gid_b,
        }),
    })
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
        let ctx = s.state.toolbar_context();
        for (gesture_id, id, value) in [(1u64, "size", 160.0), (2u64, strength_id, strength_value)] {
            s.dispatch(UiAction::ToolbarEdit {
                context: ctx,
                action: Box::new(UiAction::ToolSettingContact {
                    id: id.into(),
                    phase: ContactPhase::Down,
                    value: Some(value),
                    gesture_id,
                }),
            })
            .unwrap();
            s.dispatch(UiAction::ToolbarEdit {
                context: ctx,
                action: Box::new(UiAction::ToolSettingContact {
                    id: id.into(),
                    phase: ContactPhase::Move,
                    value: Some(value),
                    gesture_id,
                }),
            })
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
            s.dispatch(UiAction::ToolbarEdit {
                context: ctx,
                action: Box::new(UiAction::ToolSettingContact {
                    id: id.into(),
                    phase: ContactPhase::Up,
                    value: Some(value),
                    gesture_id,
                }),
            })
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
        let ctx = s.state.toolbar_context();
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            s.dispatch(UiAction::ToolbarEdit {
                context: ctx,
                action: Box::new(UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id }),
            })
            .unwrap();
        }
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

            let (target, publication) = s.engine.backend_mut().held_publications.pop().unwrap();
            let descriptor = RasterPlane::Color.descriptor_for(
                s.engine.document().composition().color,
                s.engine.document().scene().color_mode(target),
            );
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
