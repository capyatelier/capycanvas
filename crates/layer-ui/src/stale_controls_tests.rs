use crate::session::test_support::Recorder;
use crate::{
    CanvasBarKind, CanvasBarMenu, CommandId, ControlInput, Localizer, Platform,
    ToolbarNumericBinding, UiAction, UiLanguage, UiSession,
};
use layer_core::Point;
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

#[test]
fn stale_h4_vector_snap_sites_4_and_5() {
    let mut s = UiSession::blank_localized(
        Recorder::default(),
        [1400, 900],
        Platform::Gtk,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    s.set_host_attention(true);
    s.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    let mut t = 10_000_000u64;
    let send = |s: &mut UiSession<Recorder>, phase: PenPhase, pt: [f64; 2], ts: u64| {
        s.pen(PenEvent {
            device_id: 1,
            sequence: ts,
            timestamp_ns: ts,
            view_revision: s.state().camera.revision,
            surface_position: Point { x: pt[0] as f32, y: pt[1] as f32 },
            pressure: 0.7,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        });
    };
    for i in 0..32u32 {
        let a = std::f64::consts::TAU * (f64::from(i) / 32.0) * 0.98;
        let pt = [420.0 + 130.0 * a.cos(), 340.0 + 120.0 * a.sin()];
        send(&mut s, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, t);
        s.frame(t, t).unwrap();
        t += 10_000_000;
    }
    let hold_pt = [
        420.0 + 130.0 * (std::f64::consts::TAU * 0.98).cos(),
        340.0 + 120.0 * (std::f64::consts::TAU * 0.98).sin(),
    ];
    t += 550_000_000;
    s.frame(t, t).unwrap();
    send(&mut s, PenPhase::Up, hold_pt, t + 10_000_000);
    s.frame(t + 20_000_000, t + 20_000_000).unwrap();

    let bar = s.state().canvas_bar.as_ref().expect("VectorSnap bar");
    assert_eq!(bar.context.kind, CanvasBarKind::VectorSnap);
    assert_eq!(bar.items[0].menu, Some(CanvasBarMenu::EditShape));
    let menu = s.canvas_bar_choice_menu(bar.context, "edit_shape").expect("EditShape menu");
    let ellipse_action = menu.sections[0][1].action.clone().unwrap();

    s.dispatch(UiAction::ChooseSnappedShape { index: 99 }).unwrap();
    assert_eq!(
        s.state().notice.as_ref().map(|n| n.text.as_str()),
        None,
        "H4 site 5: out-of-range ChooseSnappedShape must not emit notice"
    );

    s.dispatch_user_action(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    let undo_after = s.engine().undo_len();
    s.dispatch_user_action(ellipse_action).unwrap();
    assert_eq!(
        s.state().notice.as_ref().map(|n| n.text.as_str()),
        None,
        "H4 site 4 wrapped: stale EditShape choice after Undo must not emit notice"
    );
    s.dispatch(UiAction::ChooseSnappedShape { index: 1 }).unwrap();
    assert_eq!(
        s.state().notice.as_ref().map(|n| n.text.as_str()),
        None,
        "H4 site 4 direct: stale ChooseSnappedShape after Undo must not emit notice"
    );
    assert_eq!(s.engine().undo_len(), undo_after);
}

#[test]
fn review11_f6_rejected_control_preserves_liquify_momentum() {
    const MS: u64 = 1_000_000;
    let setup = || {
        let mut s = UiSession::blank_localized(
            Recorder::default(),
            [1400, 900],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        s.set_host_attention(true);
        let stale_size_ref = s
            .test_controls()
            .resolve_toolbar_slider(ToolbarNumericBinding::BrushSize)
            .expect("brush size slider")
            .edit;
        s.dispatch(UiAction::Invoke { command: CommandId::Liquify }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 64.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "momentum".into(), value: 0.5 }).unwrap();
        let stroke = [
            (PenPhase::Down, 132.0f32, MS),
            (PenPhase::Move, 164.0, 21 * MS),
            (PenPhase::Move, 196.0, 41 * MS),
            (PenPhase::Up, 196.0, 42 * MS),
        ];
        for (seq, (phase, x, ts)) in stroke.into_iter().enumerate() {
            s.pen(PenEvent {
                device_id: 1,
                sequence: seq as u64 + 1,
                timestamp_ns: ts,
                view_revision: s.state().camera.revision,
                surface_position: Point { x, y: 128.0 },
                pressure: 0.8,
                tilt_radians: [0.0, 0.0],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            });
        }
        s.frame(42 * MS, 42 * MS).unwrap();
        (s, stale_size_ref)
    };

    let (mut baseline, _) = setup();
    baseline.frame(59 * MS, 59 * MS).unwrap();
    assert!(baseline.engine().has_active_stroke(), "baseline Liquify momentum must stay active on next 60 Hz frame");

    let (mut stale_setter_session, stale_size_ref) = setup();
    let ch = stale_setter_session
        .dispatch_user_action(ControlInput::activate(
            stale_size_ref,
            UiAction::SetToolSetting { id: "size".into(), value: 30.0 },
        ))
        .unwrap();
    assert_eq!(ch.regions, 0, "stale Size setter must return zero regions");
    stale_setter_session.frame(59 * MS, 59 * MS).unwrap();
    assert!(
        stale_setter_session.engine().has_active_stroke(),
        "rejected stale setter must not prematurely complete Liquify momentum"
    );

    let (mut unmatched_cancel_session, _) = setup();
    let ch = unmatched_cancel_session
        .dispatch_user_action(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(999)))
        .unwrap();
    assert_eq!(ch.regions, 0, "unmatched Cancel must return zero regions");
    unmatched_cancel_session.frame(59 * MS, 59 * MS).unwrap();
    assert!(
        unmatched_cancel_session.engine().has_active_stroke(),
        "rejected unmatched Cancel must not prematurely complete Liquify momentum"
    );
}

#[test]
fn toolbar_slider_fallbacks_resolve_from_active_brush_settings() {
    use layer_core::DefaultBrushPreset;
    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    let live = s.test_controls();
    let live_size = live.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().field.clone();
    let live_str = live.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().field.clone();
    assert!(live.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushSize).is_none());
    assert!(live.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushStrength).is_none());

    s.dispatch(UiAction::Invoke { command: CommandId::Hand }).unwrap();
    let hand = s.test_controls();
    assert!(hand.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_none());
    assert!(hand.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).is_none());
    let fb_size = hand.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushSize).unwrap();
    let fb_str = hand.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushStrength).unwrap();
    assert_eq!(fb_size.numeric, live_size.numeric);
    assert!((fb_size.value - live_size.value).abs() < 1e-4);
    assert_eq!(fb_str.numeric, live_str.numeric);
    assert!((fb_str.value - 0.70).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 42.0 }).unwrap();
    s.dispatch(UiAction::SetBrushStrength { value: 0.55 }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    let fill = s.test_controls();
    let fb_size = fill.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushSize).unwrap();
    let fb_str = fill.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushStrength).unwrap();
    assert!((fb_size.value - 42.0).abs() < 1e-4);
    assert!((fb_str.value - 0.55).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::ClearWater as u32 }).unwrap();
    let cw = s.test_controls();
    assert!(cw.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_some());
    assert!(cw.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).is_none());
    assert!(cw.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushSize).is_none());
    assert!(cw.resolve_toolbar_slider_fallback(ToolbarNumericBinding::BrushStrength).is_none());
}
