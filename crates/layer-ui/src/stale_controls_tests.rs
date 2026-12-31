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

fn contact_id(stream: u64, serial: u64) -> crate::ContactId {
    crate::ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap())
}

fn float_session() -> UiSession<Recorder> {
    let mut doc = layer_core::Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
    let color = doc.composition().color;
    UiSession::new(Recorder { color, ..Default::default() }, doc, [800, 600], Platform::Gtk).unwrap()
}

#[test]
fn lost_settles_setting_live_brush_effect_gradient_and_brush_curve() {
    use crate::{
        BrushCurveKey, BrushSettingsAction, ContactPhase, ControlSurface, CurveEditorAction,
        CurveEditorTarget, EffectAction, GradientDestination, GradientEdit, PenInput,
    };

    let mut s = crate::session::test_support::session(Platform::Gtk);
    let size_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 };
    let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size_down).unwrap();
    let initial_size = s.state().brush.diameter;

    let id1 = contact_id(2, 1);
    s.dispatch(ControlInput::down(size_ref, id1, 0, size_down.clone())).unwrap();
    assert!(s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);
    assert!((s.state().brush.diameter - initial_size).abs() < 1e-3);
    assert!(!s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);

    let id2 = contact_id(2, 2);
    s.dispatch(ControlInput::down(size_ref, id2, 0, size_down)).unwrap();
    s.dispatch(ControlInput::moved(id2, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(42.0), gesture_id: 0 })).unwrap();
    assert!(s.dispatch(ControlInput::lost(id2)).unwrap().control_admitted);
    assert!((s.state().brush.diameter - 42.0).abs() < 0.5);
    assert!(!s.dispatch(ControlInput::lost(id2)).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::lost(contact_id(2, 999))).unwrap().control_admitted);

    s.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
    let live_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 };
    let live_ref = s.test_controls().find_action(ControlSurface::Toolbar, &live_down).unwrap();
    let id_live = contact_id(2, 4);
    s.dispatch(ControlInput::down(live_ref, id_live, 0, live_down)).unwrap();
    s.dispatch(ControlInput::moved(id_live, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(28.0), gesture_id: 0 })).unwrap();
    assert!(s.dispatch(ControlInput::moved(id_live, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(f32::NAN), gesture_id: 0 })).is_err());
    assert!(s.dispatch(ControlInput::lost(id_live)).unwrap().control_admitted);
    assert!((s.state().brush.diameter - 28.0).abs() < 0.5);
    assert!(!s.dispatch(ControlInput::lost(id_live)).unwrap().control_admitted);

    s.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let layer_id = s.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let op_down = |v| UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Down, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity: v }) } };
    let op_move = |v| UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Move, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity: v }) } };
    let op_ref = s.test_controls().find_action(ControlSurface::LayerProperties, &op_down(1.0)).unwrap();

    let cp0 = s.engine().checkpoint();
    let id_op_same = contact_id(3, 10);
    s.dispatch(ControlInput::down(op_ref, id_op_same, 0, op_down(1.0))).unwrap();
    assert!(s.dispatch(ControlInput::lost(id_op_same)).unwrap().control_admitted);
    assert_eq!(s.engine().checkpoint(), cp0);
    assert!(!s.recovery_document().busy);

    let id_op_chg = contact_id(3, 11);
    s.dispatch(ControlInput::down(op_ref, id_op_chg, 0, op_down(1.0))).unwrap();
    s.dispatch(ControlInput::moved(id_op_chg, op_move(0.35))).unwrap();
    assert!(s.dispatch(ControlInput::lost(id_op_chg)).unwrap().control_admitted);
    assert_ne!(s.engine().checkpoint(), cp0);
    assert!(!s.recovery_document().busy);
    assert!((s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity - 0.35).abs() < 0.01);

    s.dispatch(UiAction::Invoke { command: CommandId::Gradient }).unwrap();
    let grad_epoch = s.state().document_file.epoch;
    let grad_target = GradientDestination::Tool { epoch: grad_epoch };
    let grad_stops = |s: &UiSession<Recorder>| {
        s.state().tool_extra.iter().find_map(|opt| match opt {
            crate::ToolOption::Gradient(c) => match &c.value {
                layer_core::EffectValue::Gradient(g) => Some(g.stops.clone()),
                _ => None,
            },
            _ => None,
        }).unwrap()
    };
    let grad_before = grad_stops(&s).len();
    let grad_down = UiAction::Effect {
        action: EffectAction::Gesture {
            phase: ContactPhase::Down,
            action: Box::new(EffectAction::Gradient {
                target: grad_target.clone(),
                edit: GradientEdit::Stop { index: None, position: 0.4, color: None, remove: false },
            }),
        },
    };
    let grad_ref = s.test_controls().find_action(ControlSurface::ToolPanel, &grad_down).unwrap();
    let id_grad = contact_id(7, 12);
    s.dispatch(ControlInput::down(grad_ref, id_grad, 0, grad_down)).unwrap();
    s.dispatch(ControlInput::moved(id_grad, UiAction::Effect {
        action: EffectAction::Gesture {
            phase: ContactPhase::Move,
            action: Box::new(EffectAction::Gradient {
                target: grad_target,
                edit: GradientEdit::Stop { index: Some(1), position: 0.65, color: None, remove: false },
            }),
        },
    })).unwrap();
    assert!(s.dispatch(ControlInput::lost(id_grad)).unwrap().control_admitted);
    let grad_after = grad_stops(&s);
    assert_eq!(grad_after.len(), grad_before + 1);
    assert!((grad_after[1].position - 0.65).abs() < 0.01);
    assert!(!s.dispatch(ControlInput::lost(id_grad)).unwrap().control_admitted);

    s.dispatch(UiAction::Invoke { command: CommandId::DrawingBrush }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let curve_key = BrushCurveKey::Input(PenInput::Pressure);
    let curve_view = |s: &UiSession<Recorder>| {
        s.state().brush_settings.as_ref().unwrap().pen.active.iter().find_map(|p| {
            (p.input == PenInput::Pressure).then(|| (p.curve.controls.epoch, p.curve.points.clone()))
        }).unwrap()
    };
    let (curve_epoch, curve_before) = curve_view(&s);
    let bs_curve_down = UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: curve_key },
        action: CurveEditorAction::Contact { epoch: curve_epoch, phase: ContactPhase::Down, point: [50.0, 50.0], extent: [100.0, 100.0], pick_radius: None, contact: None },
    };
    let bs_curve_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &bs_curve_down).unwrap();
    let id_bc = contact_id(6, 13);
    s.dispatch(ControlInput::down(bs_curve_ref, id_bc, 0, bs_curve_down)).unwrap();
    s.dispatch(ControlInput::moved(id_bc, UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: curve_key },
        action: CurveEditorAction::Contact { epoch: curve_epoch, phase: ContactPhase::Move, point: [50.0, 20.0], extent: [100.0, 100.0], pick_radius: None, contact: None },
    })).unwrap();
    assert!(s.dispatch(ControlInput::lost(id_bc)).unwrap().control_admitted);
    let (_, curve_after) = curve_view(&s);
    assert_ne!(curve_after, curve_before);
    assert!(!s.dispatch(ControlInput::lost(id_bc)).unwrap().control_admitted);
}

#[test]
fn lost_settles_color_bubbles_proof_calibration_and_deferred_queue() {
    use crate::proof_panel::{ProofAction, apply as apply_proof};
    use crate::{
        BubbleAction, BubbleGrab, ColorAction, ColorContactKind, ColorContactScope, ColorWheelPart,
        ContactPhase, ControlSurface, CurveEditorAction, CurveEditorTarget, DropSurface,
        PanelContent, ProofMode, ToolVariant, ToolbarControl,
    };

    let mut s = float_session();
    let ctx = s.color_edit_context();
    let color_id_a = contact_id(10, 1);
    let scope_a = ColorContactScope::new(1, ctx, ColorContactKind::Wheel).with_contact(Some(color_id_a));
    let before_color = s.state().colors.definition();
    s.dispatch(UiAction::ScopedColorContact {
        scope: scope_a,
        phase: ContactPhase::Down,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [85.0, 35.0], size: 120.0 }),
    }).unwrap();
    assert!(s.scoped_color_hold().is_some());
    assert!(s.dispatch(ControlInput::lost(color_id_a)).unwrap().control_admitted);
    assert!(s.scoped_color_hold().is_none());
    assert_ne!(s.state().colors.definition(), before_color);
    assert!(!s.dispatch(ControlInput::lost(color_id_a)).unwrap().control_admitted);

    s.select_proof_mode(ProofMode::Sdr).unwrap();
    let cp_before = s.engine().checkpoint();
    let proof_same = contact_id(15, 2);
    apply_proof(&mut s, ProofAction::Number { key: "exposure".into(), value: 0.0, phase: Some(ContactPhase::Down), document_epoch: None, contact: Some(proof_same) }).unwrap();
    assert!(s.recovery_document().busy);
    assert!(s.dispatch(ControlInput::lost(proof_same)).unwrap().control_admitted);
    assert!(!s.recovery_document().busy);
    assert_eq!(s.engine().checkpoint(), cp_before);

    let proof_chg = contact_id(15, 3);
    apply_proof(&mut s, ProofAction::Number { key: "exposure".into(), value: 0.0, phase: Some(ContactPhase::Down), document_epoch: None, contact: Some(proof_chg) }).unwrap();
    apply_proof(&mut s, ProofAction::Number { key: "exposure".into(), value: 0.85, phase: Some(ContactPhase::Move), document_epoch: None, contact: Some(proof_chg) }).unwrap();
    assert!(s.dispatch(ControlInput::lost(proof_chg)).unwrap().control_admitted);
    assert!(!s.recovery_document().busy);
    assert_ne!(s.engine().checkpoint(), cp_before);
    assert!((s.effective_sdr_rendition().exposure - 0.85).abs() < 1e-4);

    s.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
    let cal_id = s.state().pressure_calibration.as_ref().unwrap().id;
    let cal_epoch = s.state().pressure_calibration.as_ref().unwrap().editor.controls.epoch;
    let cal_before = s.state().pressure_calibration.as_ref().unwrap().editor.points.clone();
    let cal_cid = contact_id(16, 4);
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::Pressure { id: cal_id },
        action: CurveEditorAction::Contact { epoch: cal_epoch, phase: ContactPhase::Down, point: [50.0, 50.0], extent: [100.0, 100.0], pick_radius: None, contact: Some(cal_cid) },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::Pressure { id: cal_id },
        action: CurveEditorAction::Contact { epoch: cal_epoch, phase: ContactPhase::Move, point: [50.0, 20.0], extent: [100.0, 100.0], pick_radius: None, contact: Some(cal_cid) },
    }).unwrap();
    assert!(s.dispatch(ControlInput::lost(cal_cid)).unwrap().control_admitted);
    let cal_after = s.state().pressure_calibration.as_ref().unwrap().editor.points.clone();
    assert_ne!(cal_after, cal_before);
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::Pressure { id: cal_id },
        action: CurveEditorAction::Contact { epoch: cal_epoch, phase: ContactPhase::Cancel, point: [0.0, 0.0], extent: [100.0, 100.0], pick_radius: None, contact: Some(cal_cid) },
    }).unwrap();
    assert_eq!(s.state().pressure_calibration.as_ref().unwrap().editor.points, cal_after);

    let mut bs = float_session();
    bs.dispatch(UiAction::SetColor { rgba: [0.8, 0.2, 0.2, 1.0] }).unwrap();
    let grab_ring = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
    for phase in [ContactPhase::Down, ContactPhase::Up] {
        bs.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab: grab_ring, phase, position: [400.0, 300.0], viewport: [800.0, 600.0], velocity: None, drop_under: DropSurface::Canvas },
        }).unwrap();
    }
    let ring_bubble = bs.bubbles()[0].clone();
    if ring_bubble.rings.is_empty() {
        bs.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id: ring_bubble.id } }).unwrap();
    }
    let ring_bubble = bs.bubbles()[0].clone();
    let ring = &ring_bubble.rings[0];
    let ring_setting = ring.setting;
    let arc = ring.arc;
    let ring_val = |s: &UiSession<Recorder>| s.state().tool_settings.iter().find(|t| t.id == ring_setting).unwrap().value;
    let ring_cid = contact_id(11, 5);
    bs.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: ring_bubble.id, phase: ContactPhase::Down, position: arc.point(0.25), contact: Some(ring_cid) } }).unwrap();
    let mid_val = ring_val(&bs);
    bs.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: ring_bubble.id, phase: ContactPhase::Move, position: arc.point(0.8), contact: Some(ring_cid) } }).unwrap();
    assert!(bs.dispatch(ControlInput::lost(ring_cid)).unwrap().control_admitted);
    assert!((ring_val(&bs) - mid_val).abs() > 1e-3);
    assert!(!bs.dispatch(ControlInput::lost(ring_cid)).unwrap().control_admitted);

    let ring_cancel_cid = contact_id(11, 51);
    let before_cancel_val = ring_val(&bs);
    bs.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: ring_bubble.id, phase: ContactPhase::Down, position: arc.point(0.25), contact: Some(ring_cancel_cid) } }).unwrap();
    bs.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: ring_bubble.id, phase: ContactPhase::Move, position: arc.point(0.1), contact: Some(ring_cancel_cid) } }).unwrap();
    assert!(bs.dispatch(ControlInput::cancel(ring_cancel_cid)).unwrap().control_admitted);
    assert!((ring_val(&bs) - before_cancel_val).abs() < 1e-3);

    let color_tile = bs.state().workspace.layout.panels.iter().find_map(|cfg| {
        let PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        tiles.iter().find(|t| t.control == ToolbarControl::Color).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
    });
    if let Some(grab_color) = color_tile {
        for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
            bs.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab: grab_color, phase, position: [400.0, 400.0], viewport: [800.0, 600.0], velocity: None, drop_under: DropSurface::Canvas },
            }).unwrap();
        }
        let color_bubble = bs.bubbles().into_iter().find(|b| b.color.is_some()).unwrap();
        let wheel_cid = contact_id(12, 6);
        let before_col = bs.state().colors.definition();
        bs.dispatch(UiAction::Bubble {
            action: BubbleAction::Wheel { id: color_bubble.id, phase: ContactPhase::Down, part: ColorWheelPart::Hue, position: [30.0, 0.0], pointer: None, contact: Some(wheel_cid) },
        }).unwrap();
        bs.dispatch(UiAction::Bubble {
            action: BubbleAction::Wheel { id: color_bubble.id, phase: ContactPhase::Move, part: ColorWheelPart::Hue, position: [0.0, 30.0], pointer: None, contact: Some(wheel_cid) },
        }).unwrap();
        assert!(bs.dispatch(ControlInput::lost(wheel_cid)).unwrap().control_admitted);
        assert_ne!(bs.state().colors.definition(), before_col);
        assert!(!bs.dispatch(ControlInput::lost(wheel_cid)).unwrap().control_admitted);

        let wheel_cancel_cid = contact_id(12, 61);
        let before_cancel_col = bs.state().colors.definition();
        bs.dispatch(UiAction::Bubble {
            action: BubbleAction::Wheel { id: color_bubble.id, phase: ContactPhase::Down, part: ColorWheelPart::Hue, position: [30.0, 0.0], pointer: None, contact: Some(wheel_cancel_cid) },
        }).unwrap();
        assert!(bs.dispatch(ControlInput::cancel(wheel_cancel_cid)).unwrap().control_admitted);
        assert_eq!(bs.state().colors.definition(), before_cancel_col);
    }

    let mut ds = crate::session::test_support::session(Platform::Gtk);
    ds.frame(1, 1).unwrap();
    let before_size = ds.state().brush.diameter;
    let size_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(36.0), gesture_id: 0 };
    let size_move = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(64.0), gesture_id: 0 };
    let size_ref = ds.test_controls().find_action(ControlSurface::Toolbar, &size_down).unwrap();
    let pen_sample = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: seq * 1_000_000,
        view_revision: s.state().camera.revision,
        surface_position: Point { x, y: 100.0 },
        pressure: if phase == PenPhase::Up { 0.0 } else { 0.6 },
        tilt_radians: [0.0, 0.0],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: ToolKind::Pen,
        flags: SampleFlags::PRIMARY,
    };
    ds.renderer_mut().painting_unready = true;
    ds.pen(pen_sample(&ds, 1, PenPhase::Down, 100.0));
    ds.pen(pen_sample(&ds, 2, PenPhase::Up, 110.0));
    let pending_id = contact_id(2, 20);
    ds.dispatch(ControlInput::down(size_ref, pending_id, 0, size_down)).unwrap();
    ds.dispatch(ControlInput::moved(pending_id, size_move)).unwrap();
    assert!((ds.state().brush.diameter - before_size).abs() < 1e-3);
    assert!(ds.dispatch(ControlInput::lost(pending_id)).unwrap().control_admitted);
    ds.renderer_mut().painting_unready = false;
    for frame in 2..40 {
        ds.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
    assert!((ds.state().brush.diameter - 64.0).abs() < 0.5);
    assert!(!ds.dispatch(ControlInput::lost(pending_id)).unwrap().control_admitted);

    let ctx_d = ds.color_edit_context();
    let mid_id = contact_id(10, 21);
    let mid_scope = ColorContactScope::new(2, ctx_d, ColorContactKind::Wheel).with_contact(Some(mid_id));
    let col_before = ds.state().colors.definition();
    ds.dispatch(UiAction::ScopedColorContact {
        scope: mid_scope,
        phase: ContactPhase::Down,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [40.0, 40.0], size: 120.0 }),
    }).unwrap();
    let col_after_down = ds.state().colors.definition();
    assert_ne!(col_after_down, col_before);
    assert!(ds.scoped_color_hold().is_some());
    ds.renderer_mut().painting_unready = true;
    ds.pen(pen_sample(&ds, 3, PenPhase::Down, 120.0));
    ds.pen(pen_sample(&ds, 4, PenPhase::Up, 130.0));
    ds.dispatch(UiAction::ScopedColorContact {
        scope: mid_scope,
        phase: ContactPhase::Move,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [95.0, 20.0], size: 120.0 }),
    }).unwrap();
    assert_eq!(ds.state().colors.definition(), col_after_down);
    assert!(ds.dispatch(ControlInput::lost(mid_id)).unwrap().control_admitted);
    ds.renderer_mut().painting_unready = false;
    for frame in 40..80 {
        ds.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
    assert_ne!(ds.state().colors.definition(), col_after_down);
    assert_ne!(ds.state().colors.definition(), col_before);
    assert!(ds.scoped_color_hold().is_none());
    assert!(!ds.dispatch(ControlInput::lost(mid_id)).unwrap().control_admitted);
}
