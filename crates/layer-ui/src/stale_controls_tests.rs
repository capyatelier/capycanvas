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

#[test]
fn occupied_place_refuses_second_press_while_disjoint_places_run_together() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface};
    use crate::proof_panel::{ProofAction, SdrControlEdit};
    use crate::session::test_support::Recorder;
    use crate::{
        BubbleAction, BubbleGrab, ColorAction, ColorContactKind, ColorContactScope, ColorLibraryAction,
        ColorShape, ColorSlot, ColorWheelPart, CommandId, ContactPhase, CurveEditorAction,
        CurveEditorTarget, DropSurface, EffectAction, GradientDestination, GradientEdit, LayerAction,
        Platform, UiAction, UiSession,
    };
    use layer_core::Point;
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let op = |phase, value| UiAction::ToolSettingContact { id: "opacity".into(), phase, value, gesture_id: 0 };
    let pen_ev = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state().camera.revision,
        surface_position: Point { x, y: 120.0 }, pressure: if phase == PenPhase::Up { 0.0 } else { 0.6 },
        tilt_radians: [0.0, 0.0], twist_radians: 0.0, distance: 0.0, phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
    };

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        let before_size = s.state().brush.diameter;
        let before_opacity = s.state().brush.opacity;
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let op_ref = controls.find_action(ControlSurface::Toolbar, &op(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &op(ContactPhase::Down, None)))
            .unwrap();
        let id1 = cid(1, 1);
        let id2 = cid(1, 2);
        let id3 = cid(1, 3);
        assert!(s.dispatch(ControlInput::down(size_ref, id1, 0, sz(ContactPhase::Down, Some(before_size)))).unwrap().control_admitted);
        s.dispatch(ControlInput::moved(id1, sz(ContactPhase::Move, Some(52.0)))).unwrap();
        assert!(!s.dispatch(ControlInput::down(op_ref, id2, 0, op(ContactPhase::Down, Some(0.3)))).unwrap().control_admitted);
        assert!((s.state().brush.opacity - before_opacity).abs() < 1e-3);
        assert!(!s.dispatch(ControlInput::moved(id2, op(ContactPhase::Move, Some(0.2)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::up(id2, op(ContactPhase::Up, Some(0.2)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::cancel(id2)).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::lost(id2)).unwrap().control_admitted);
        assert!((s.state().brush.diameter - 52.0).abs() < 0.5, "first drag undisturbed");

        s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.25 }).unwrap();
        s.dispatch(UiAction::StepToolSetting { id: "size".into(), steps: 2.0 }).unwrap();
        s.dispatch(UiAction::ResetToolSetting { id: "size".into() }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: 0.15 }).unwrap();
        assert!((s.state().brush.opacity - before_opacity).abs() < 1e-3);
        assert!((s.state().brush.diameter - 52.0).abs() < 0.5);

        assert!(s.dispatch(ControlInput::up(id1, sz(ContactPhase::Up, Some(52.0)))).unwrap().control_admitted);
        assert!((s.state().brush.diameter - 52.0).abs() < 0.5);

        assert!(!s.dispatch(ControlInput::down(op_ref, id2, 0, op(ContactPhase::Down, Some(0.3)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::up(id2, op(ContactPhase::Up, Some(0.3)))).unwrap().control_admitted);
        let reset_ref = s.test_controls().find_action(ControlSurface::Toolbar, &UiAction::ResetToolSetting { id: "size".into() }).unwrap();
        s.dispatch(ControlInput::tap(reset_ref)).unwrap();
        let dt_refused = ControlInput::double_tap(
            reset_ref,
            UiAction::ResetToolSetting { id: "size".into() },
            Some(ControlInput::Up { id: id2, action: Box::new(sz(ContactPhase::Up, Some(10.0))) }),
        );
        assert!(!s.dispatch(dt_refused).unwrap().control_admitted);
        assert!((s.state().brush.diameter - 52.0).abs() < 0.5, "refused ID double-tap never resets even after release");

        assert!(s.dispatch(ControlInput::down(op_ref, id3, 0, op(ContactPhase::Down, Some(0.35)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id3, op(ContactPhase::Up, Some(0.35)))).unwrap().control_admitted);
        assert!((s.state().brush.opacity - 0.35).abs() < 0.02);
    }

    for wheel_first in [false, true] {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
        let before_size = s.state().brush.diameter;
        let before_col = s.state().colors.definition();
        let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let id_sz = cid(2, 10);
        let id_col = cid(3, 10);
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(id_col));
        let start_size = |s: &mut UiSession<Recorder>| {
            assert!(s.dispatch(ControlInput::down(size_ref, id_sz, 0, sz(ContactPhase::Down, Some(before_size)))).unwrap().control_admitted);
        };
        let start_wheel = |s: &mut UiSession<Recorder>| {
            let ch = s.dispatch(UiAction::ScopedColorContact {
                scope, phase: ContactPhase::Down,
                action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [55.0, 55.0], size: 160.0 }),
            }).unwrap();
            assert_ne!(ch.regions, 0);
        };
        if wheel_first { start_wheel(&mut s); start_size(&mut s); } else { start_size(&mut s); start_wheel(&mut s); }
        s.dispatch(ControlInput::moved(id_sz, sz(ContactPhase::Move, Some(68.0)))).unwrap();
        s.dispatch(UiAction::ScopedColorContact {
            scope, phase: ContactPhase::Move,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [110.0, 40.0], size: 160.0 }),
        }).unwrap();
        assert!((s.state().brush.diameter - 68.0).abs() < 0.5, "wheel_first={wheel_first}");
        assert_ne!(s.state().colors.definition(), before_col, "wheel_first={wheel_first}");
        let held_col = s.state().colors.definition();
        let swatch_id = s.state().color_library.active_palette().swatches.first().map(|sw| sw.id);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.9, 0.2, 1.0] }).unwrap();
        if let Some(sw) = swatch_id {
            s.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: sw } } }).unwrap();
        }
        assert_eq!(s.state().colors.definition(), held_col, "color swatch/setter refused while wheel runs");
        s.dispatch(ControlInput::up(id_sz, sz(ContactPhase::Up, Some(68.0)))).unwrap();
        s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Up, action: None }).unwrap();
        assert!((s.state().brush.diameter - 68.0).abs() < 0.5);
        assert_eq!(s.state().colors.definition(), held_col);
    }

    for opacity_first in [false, true] {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let layer_id = s.state().layer_tools.editing_layer.as_ref().unwrap().id;
        let lay_op = |phase, opacity| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity }) },
        };
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let op_ref = controls.find_action(ControlSurface::LayerProperties, &lay_op(ContactPhase::Down, 1.0)).unwrap();
        let id_sz = cid(4, 1);
        let id_op = cid(5, 1);
        if opacity_first {
            assert!(s.dispatch(ControlInput::down(op_ref, id_op, 0, lay_op(ContactPhase::Down, 1.0))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(size_ref, id_sz, 0, sz(ContactPhase::Down, Some(24.0)))).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::down(size_ref, id_sz, 0, sz(ContactPhase::Down, Some(24.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(op_ref, id_op, 0, lay_op(ContactPhase::Down, 1.0))).unwrap().control_admitted);
        }
        s.dispatch(ControlInput::moved(id_sz, sz(ContactPhase::Move, Some(58.0)))).unwrap();
        s.dispatch(ControlInput::moved(id_op, lay_op(ContactPhase::Move, 0.45))).unwrap();
        s.dispatch(UiAction::SetLayerOpacity { id: Some(layer_id), opacity: 0.9 }).unwrap();
        let cur_op = s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity;
        assert!((cur_op - 0.45).abs() < 1e-3, "opacity_first={opacity_first}: SetLayerOpacity refused while dragging");
        s.dispatch(ControlInput::up(id_op, lay_op(ContactPhase::Up, 0.45))).unwrap();
        s.dispatch(ControlInput::up(id_sz, sz(ContactPhase::Up, Some(58.0)))).unwrap();
        assert!((s.state().brush.diameter - 58.0).abs() < 0.5);
        assert!((s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity - 0.45).abs() < 1e-3);
    }

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let id1 = cid(6, 1);
        let id2 = cid(6, 2);
        let id_col = cid(7, 1);
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(id_col));
        s.renderer_mut().painting_unready = true;
        s.pen(pen_ev(&s, 1, PenPhase::Down, 100.0));
        s.pen(pen_ev(&s, 2, PenPhase::Up, 110.0));
        assert!(s.dispatch(ControlInput::down(size_ref, id1, 0, sz(ContactPhase::Down, Some(30.0)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::down(size_ref, id2, 0, sz(ContactPhase::Down, Some(90.0)))).unwrap().control_admitted);
        s.dispatch(UiAction::ScopedColorContact {
            scope, phase: ContactPhase::Down,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [50.0, 50.0], size: 160.0 }),
        }).unwrap();
        assert!(s.dispatch(ControlInput::moved(id1, sz(ContactPhase::Move, Some(44.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id1, sz(ContactPhase::Up, Some(44.0)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::moved(id1, sz(ContactPhase::Move, Some(99.0)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::cancel(id1)).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);
        s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Up, action: None }).unwrap();
        s.renderer_mut().painting_unready = false;
        for f in 2..40 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        assert!((s.state().brush.diameter - 44.0).abs() < 0.5, "queued Up value kept, post-end Move/Cancel ignored");
        assert!(!s.dispatch(ControlInput::down(size_ref, id2, 0, sz(ContactPhase::Down, Some(77.0)))).unwrap().control_admitted);
        let id4 = cid(6, 4);
        assert!(s.dispatch(ControlInput::down(size_ref, id4, 0, sz(ContactPhase::Down, Some(77.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id4, sz(ContactPhase::Up, Some(77.0)))).unwrap().control_admitted);
        assert!((s.state().brush.diameter - 77.0).abs() < 0.5);

        let strength_binding = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().clone();
        let strength_id = strength_binding.field.id;
        let st = |phase, value| UiAction::ToolSettingContact { id: strength_id.into(), phase, value, gesture_id: 0 };
        let size_ref2 = s.test_controls().find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let (id_a, id_b, id_c, id_e, id_d) = (cid(6, 10), cid(6, 11), cid(6, 12), cid(6, 13), cid(6, 14));
        s.renderer_mut().painting_unready = true;
        s.pen(pen_ev(&s, 3, PenPhase::Down, 120.0));
        s.pen(pen_ev(&s, 4, PenPhase::Up, 130.0));
        assert!(s.dispatch(ControlInput::down(size_ref2, id_a, 0, sz(ContactPhase::Down, Some(24.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id_a, sz(ContactPhase::Up, Some(24.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(size_ref2, id_b, 0, sz(ContactPhase::Down, Some(42.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id_b, sz(ContactPhase::Up, Some(42.0)))).unwrap().control_admitted);
        s.renderer_mut().painting_unready = false;
        for f in 40..80 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        assert!((s.state().brush.diameter - 42.0).abs() < 0.5, "second queued Size drag after first Up commits 42");

        let size_ref3 = s.test_controls().find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let strength_ref3 = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().edit;
        s.renderer_mut().painting_unready = true;
        s.pen(pen_ev(&s, 5, PenPhase::Down, 140.0));
        s.pen(pen_ev(&s, 6, PenPhase::Up, 150.0));
        assert!(s.dispatch(ControlInput::down(size_ref3, id_c, 0, sz(ContactPhase::Down, Some(30.0)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::down(size_ref3, id_e, 0, sz(ContactPhase::Down, Some(50.0)))).unwrap().control_admitted, "second Size refused while Size queued");
        assert!(s.dispatch(ControlInput::down(strength_ref3, id_d, 0, st(ContactPhase::Down, Some(0.25)))).unwrap().control_admitted, "Strength admitted beside queued Size");
        assert!(s.dispatch(ControlInput::up(id_d, st(ContactPhase::Up, Some(0.25)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id_c, sz(ContactPhase::Up, Some(30.0)))).unwrap().control_admitted);
        s.renderer_mut().painting_unready = false;
        for f in 80..120 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        assert!((s.state().brush.diameter - 30.0).abs() < 0.5);
        let after_strength = s.state().tool_settings.iter().find(|t| t.id == strength_id).unwrap().value;
        assert!((after_strength - 0.25).abs() < 1e-3, "Strength admitted beside queued Size commits 0.25: {after_strength}");
    }

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
        assert!(!s.state().colors.transparent());
        let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let id_sz = cid(8, 1);
        assert!(s.dispatch(ControlInput::down(size_ref, id_sz, 0, sz(ContactPhase::Down, None))).unwrap().control_admitted);
        s.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
        assert!(s.state().colors.transparent(), "ToggleTransparent changes COLOR beside held Size on vector layer");
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        assert!(s.state().colors.transparent(), "Select(Transparent) stays Transparent beside held Size");
        s.dispatch(ControlInput::up(id_sz, sz(ContactPhase::Up, Some(18.0)))).unwrap();
        assert!((s.state().brush.diameter - 18.0).abs() < 0.5);
        s.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
        assert!(!s.state().colors.transparent(), "final ToggleTransparent returns to opaque");
    }

    {
        let mut doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut s = UiSession::new(Recorder { color: doc.composition().color, ..Default::default() }, doc, [1000, 1000], Platform::Gtk).unwrap();
        s.frame(1, 1).unwrap();
        let p1 = cid(9, 1);
        let p2 = cid(9, 2);
        crate::proof_panel::apply(&mut s, ProofAction::Number { key: "exposure".into(), value: 0.7, phase: Some(ContactPhase::Down), document_epoch: None, contact: Some(p1) }).unwrap();
        let held_exp = s.effective_sdr_rendition().exposure;
        assert!((held_exp - 0.7).abs() < 1e-3);
        let r2 = crate::proof_panel::apply(&mut s, ProofAction::Number { key: "exposure".into(), value: -0.5, phase: Some(ContactPhase::Down), document_epoch: None, contact: Some(p2) }).unwrap();
        assert!(!r2.control_admitted);
        crate::proof_panel::apply(&mut s, ProofAction::Control { part: 1, edit: SdrControlEdit::Reset, phase: None, document_epoch: None }).unwrap();
        assert!((s.effective_sdr_rendition().exposure - held_exp).abs() < 1e-3, "discrete Proof control refused while held");
        assert!(s.dispatch(ControlInput::lost(p1)).unwrap().control_admitted);
        assert!(!crate::proof_panel::apply(&mut s, ProofAction::Number { key: "exposure".into(), value: -0.5, phase: Some(ContactPhase::Down), document_epoch: None, contact: Some(p2) }).unwrap().control_admitted);
        assert!((s.effective_sdr_rendition().exposure - held_exp).abs() < 1e-3);

        s.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
        let cal_id = s.state().pressure_calibration.as_ref().unwrap().id;
        let epoch = s.state().pressure_calibration.as_ref().unwrap().editor.controls.epoch;
        let before_cal = s.state().pressure_calibration.as_ref().unwrap().editor.points.len();
        let c1 = cid(10, 1);
        let c2 = cid(10, 2);
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::Pressure { id: cal_id },
            action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [50.0, 50.0], extent: [100.0, 100.0], pick_radius: None, contact: Some(c1) },
        }).unwrap();
        let after_c1 = s.state().pressure_calibration.as_ref().unwrap().editor.points.clone();
        assert_eq!(after_c1.len(), before_cal + 1);
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::Pressure { id: cal_id },
            action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [25.0, 25.0], extent: [100.0, 100.0], pick_radius: None, contact: Some(c2) },
        }).unwrap();
        assert_eq!(s.state().pressure_calibration.as_ref().unwrap().editor.points, after_c1, "second calibration Down refused");
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::Pressure { id: cal_id },
            action: CurveEditorAction::RemoveAt { epoch, point: [50.0, 50.0], extent: [100.0, 100.0], point_count: Some(after_c1.len()), first_point: Some([50.0, 50.0]), pick_radius: None, contact: Some(c2) },
        }).unwrap();
        assert_eq!(s.state().pressure_calibration.as_ref().unwrap().editor.points, after_c1, "refused ID RemoveAt ignored");
        s.dispatch(ControlInput::lost(c1)).unwrap();
        s.dispatch(UiAction::CurveEditor {
            target: CurveEditorTarget::Pressure { id: cal_id },
            action: CurveEditorAction::RemoveAt { epoch, point: [50.0, 50.0], extent: [100.0, 100.0], point_count: Some(after_c1.len()), first_point: Some([50.0, 50.0]), pick_radius: None, contact: Some(c2) },
        }).unwrap();
        assert_eq!(s.state().pressure_calibration.as_ref().unwrap().editor.points, after_c1, "refused ID RemoveAt still ignored after release");
    }

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        let grab = BubbleGrab::Variant { variant: crate::ToolVariant::BrushPreset { id: s.state().brush.preset } };
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            s.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: [400.0, 300.0], viewport: [800.0, 600.0], velocity: None, drop_under: DropSurface::Canvas },
            }).unwrap();
        }
        let bubble = s.bubbles().into_iter().next().unwrap();
        if bubble.rings.is_empty() {
            s.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id: bubble.id } }).unwrap();
        }
        let bubble = s.bubbles().into_iter().next().unwrap();
        let arc = bubble.rings[0].arc;
        let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
        let sz_id = cid(11, 1);
        let ring_id = cid(11, 2);
        s.dispatch(ControlInput::down(size_ref, sz_id, 0, sz(ContactPhase::Down, Some(60.0)))).unwrap();
        let ring_down = s.dispatch(UiAction::Bubble {
            action: BubbleAction::Ring { id: bubble.id, phase: ContactPhase::Down, position: arc.point(0.2), contact: Some(ring_id) },
        }).unwrap();
        assert!(!ring_down.control_admitted);
        s.dispatch(ControlInput::up(sz_id, sz(ContactPhase::Up, Some(60.0)))).unwrap();
        let after_cancel = s.dispatch(UiAction::Bubble {
            action: BubbleAction::AfterCancel {
                contact: ring_id,
                then: Box::new(BubbleAction::ResetRing { id: bubble.id, position: arc.point(0.2) }),
            },
        }).unwrap();
        assert!(!after_cancel.control_admitted, "AfterCancel for refused ring ID ignored even after Size lifted");
        assert!((s.state().brush.diameter - 60.0).abs() < 0.5, "refused AfterCancel did not reset brush size");

        s.dispatch(UiAction::Invoke { command: CommandId::Gradient }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let layer_id = s.state().layer_tools.editing_layer.as_ref().unwrap().id;
        let doc_epoch = s.state().document_file.epoch;
        let grad_dest = GradientDestination::Tool { epoch: doc_epoch };
        let grad_down_act = grad_dest.edit_action(GradientEdit::Stop { index: Some(0), position: 0.0, color: None, remove: false }, Some(ContactPhase::Down));
        let lay_op_down = UiAction::Effect {
            action: EffectAction::Gesture { phase: ContactPhase::Down, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity: 0.8 }) },
        };
        let controls = s.test_controls();
        let op_ref = controls.find_action(ControlSurface::LayerProperties, &lay_op_down).unwrap();
        let grad_ref = controls.find_action(ControlSurface::SettingsBar, &grad_dest.edit_action(GradientEdit::Reset, None))
            .or_else(|| controls.find_action(ControlSurface::Toolbar, &grad_dest.edit_action(GradientEdit::Reset, None)))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &grad_dest.edit_action(GradientEdit::Reset, None)))
            .unwrap();
        let op_id = cid(12, 1);
        let grad_refused = cid(12, 2);
        let grad_fresh = cid(12, 3);
        let original = s.state().tool_extra.iter().find_map(|option| match option {
            crate::ToolOption::Gradient(control) => match &control.value {
                layer_core::EffectValue::Gradient(def) => Some(def.clone()),
                _ => None,
            },
            _ => None,
        }).unwrap();
        let menu_target = crate::GradientColorTarget {
            document_epoch: doc_epoch,
            destination: grad_dest.clone(),
            index: 0,
            original,
            trial_serial: None,
        };
        let menu_up = grad_dest.edit_action(GradientEdit::OpenColorMenu { target: Box::new(menu_target) }, Some(ContactPhase::Up));
        assert!(s.dispatch(ControlInput::down(op_ref, op_id, 0, lay_op_down)).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::down(grad_ref, grad_refused, 0, grad_down_act.clone())).unwrap().control_admitted);
        s.dispatch(ControlInput::up(op_id, UiAction::Effect {
            action: EffectAction::Gesture { phase: ContactPhase::Up, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity: 0.8 }) },
        })).unwrap();
        let reqs_before = s.state().requests.len();
        assert!(!s.dispatch(ControlInput::up(grad_refused, menu_up.clone())).unwrap().control_admitted);
        assert_eq!(s.state().requests.len(), reqs_before, "refused gradient stop tap never opens color menu");
        assert!(s.dispatch(ControlInput::down(grad_ref, grad_fresh, 0, grad_down_act)).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(grad_fresh, menu_up)).unwrap().control_admitted);
        assert_eq!(s.state().requests.len(), reqs_before + 1, "admitted gradient stop tap opens color menu");
    }

    {
        use crate::{BrushCurveKey, BrushSettingsAction, BrushSettingsSection, PenInput};
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } }).unwrap();
        let key = BrushCurveKey::Input(PenInput::Pressure);
        let target = CurveEditorTarget::BrushInput { key };
        let pressure_view = |s: &UiSession<Recorder>| {
            let pen = s.state().brush_settings.as_ref().unwrap().pen.active.iter()
                .find(|p| p.input == PenInput::Pressure).unwrap();
            let binding = &pen.bindings[0];
            (pen.curve.controls.epoch, pen.curve.points.clone(), binding.dynamic_id, binding.amount.value)
        };
        let (epoch, curve_before, amount_id, amount_before) = pressure_view(&s);
        let target_amount = if amount_before > 0.5 { 0.2 } else { 0.8 };
        let amount_act = |phase, value| UiAction::ToolSettingContact {
            id: amount_id.into(), phase, value, gesture_id: 0,
        };
        let controls = s.test_controls();
        let curve_ref = controls.find_action(ControlSurface::BrushSettings, &UiAction::CurveEditor {
            target: target.clone(),
            action: CurveEditorAction::Reset,
        }).unwrap();
        let amount_ref = controls.find_action(ControlSurface::BrushSettings, &amount_act(ContactPhase::Down, None)).unwrap();
        let curve_pt = |phase, point| UiAction::CurveEditor {
            target: target.clone(),
            action: CurveEditorAction::Contact { epoch, phase, point, extent: [100.0, 100.0], pick_radius: None, contact: None },
        };
        let c_id = cid(13, 1);
        let a_id = cid(14, 1);
        assert!(s.dispatch(ControlInput::down(curve_ref, c_id, 0, curve_pt(ContactPhase::Down, [50.0, 50.0]))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(c_id, curve_pt(ContactPhase::Move, [50.0, 20.0]))).unwrap().control_admitted);

        assert!(s.dispatch(ControlInput::down(amount_ref, a_id, 0, amount_act(ContactPhase::Down, Some(amount_before)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(a_id, amount_act(ContactPhase::Move, Some(target_amount)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(a_id, amount_act(ContactPhase::Up, Some(target_amount)))).unwrap().control_admitted);
        let (_, _, _, amount_after) = pressure_view(&s);
        assert!((amount_after - target_amount).abs() < 0.05, "Amount slider runs while brush curve is held");

        let reset_all_ref = s.test_controls().find_action(
            ControlSurface::BrushSettings,
            &UiAction::BrushSettings { action: BrushSettingsAction::ResetAll },
        ).unwrap();
        assert!(!s.dispatch(ControlInput::activate(
            reset_all_ref,
            UiAction::BrushSettings { action: BrushSettingsAction::ResetAll },
        )).unwrap().control_admitted);
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
        assert!((pressure_view(&s).3 - amount_after).abs() < 1e-3, "Reset All is refused while brush curve is held");

        assert!(s.dispatch(ControlInput::moved(c_id, curve_pt(ContactPhase::Move, [50.0, 15.0]))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c_id, curve_pt(ContactPhase::Up, [50.0, 15.0]))).unwrap().control_admitted);
        assert_ne!(pressure_view(&s).1, curve_before, "held brush curve finishes and commits");

        let reset_all_ref2 = s.test_controls().find_action(
            ControlSurface::BrushSettings,
            &UiAction::BrushSettings { action: BrushSettingsAction::ResetAll },
        ).unwrap();
        assert!(s.dispatch(ControlInput::activate(
            reset_all_ref2,
            UiAction::BrushSettings { action: BrushSettingsAction::ResetAll },
        )).unwrap().control_admitted);
        assert!((pressure_view(&s).3 - amount_before).abs() < 1e-3, "Reset All runs after brush curve lifts");
        assert_eq!(pressure_view(&s).1, curve_before);
    }
}

#[test]
fn double_tap_removes_owned_curve_point_and_malformed_ends_cancel_only_owner() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface};
    use crate::{
        BrushCurveKey, BrushSettingsAction, CommandId, ContactPhase, CurveEditorAction,
        CurveEditorTarget, EffectAction, PenInput, Platform, UiAction,
    };

    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());

    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let key = BrushCurveKey::Input(PenInput::Pressure);
    let target = CurveEditorTarget::BrushInput { key };
    let curve_view = |s: &UiSession<Recorder>| {
        s.state().brush_settings.as_ref().unwrap().pen.active.iter().find_map(|p| {
            (p.input == PenInput::Pressure).then(|| (p.curve.controls.epoch, p.curve.points.clone()))
        }).unwrap()
    };
    let (epoch, before_knot) = curve_view(&s);
    let curve_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Reset,
    }).unwrap();
    let add_id = cid(20, 1);
    let curve_pt = |phase, point| UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Contact { epoch, phase, point, extent: [100.0, 100.0], pick_radius: None, contact: None },
    };
    s.dispatch(ControlInput::down(curve_ref, add_id, 0, curve_pt(ContactPhase::Down, [50.0, 35.0]))).unwrap();
    s.dispatch(ControlInput::up(add_id, curve_pt(ContactPhase::Up, [50.0, 35.0]))).unwrap();
    let (epoch2, with_knot) = curve_view(&s);
    assert_eq!(with_knot.len(), before_knot.len() + 1, "inner knot added");

    let curve_ref2 = s.test_controls().find_action(ControlSurface::BrushSettings, &UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Reset,
    }).unwrap();
    let tap1 = cid(20, 2);
    let tap2 = cid(20, 3);
    let curve_pt2 = |phase, point| UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Contact { epoch: epoch2, phase, point, extent: [100.0, 100.0], pick_radius: None, contact: None },
    };
    s.dispatch(ControlInput::down(curve_ref2, tap1, 0, curve_pt2(ContactPhase::Down, [50.0, 35.0]))).unwrap();
    s.dispatch(ControlInput::up(tap1, curve_pt2(ContactPhase::Up, [50.0, 35.0]))).unwrap();
    s.dispatch(ControlInput::down(curve_ref2, tap2, 0, curve_pt2(ContactPhase::Down, [50.0, 35.0]))).unwrap();
    let remove = UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::RemoveAt {
            epoch: epoch2, point: [50.0, 35.0], extent: [100.0, 100.0],
            point_count: Some(with_knot.len()), first_point: Some([50.0, 35.0]), pick_radius: None, contact: None,
        },
    };
    let fb = ControlInput::Up { id: tap2, action: Box::new(curve_pt2(ContactPhase::Up, [50.0, 35.0])) };
    assert!(s.dispatch(ControlInput::double_tap(curve_ref2, remove, Some(fb))).unwrap().control_admitted);
    let (_, after_remove) = curve_view(&s);
    assert_eq!(after_remove.len(), before_knot.len(), "double-tap on inner knot removes it instead of only cancelling");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert_eq!(curve_view(&s).1, with_knot, "one Undo step restores the removed knot");

    s.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let layer_id = s.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let lay_op = |phase, opacity| UiAction::Effect {
        action: EffectAction::Gesture { phase, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity }) },
    };
    let controls = s.test_controls();
    let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None)).unwrap();
    let reset_ref = controls.find_action(ControlSurface::Toolbar, &UiAction::ResetToolSetting { id: "size".into() }).unwrap();
    let op_ref = controls.find_action(ControlSurface::LayerProperties, &lay_op(ContactPhase::Down, 1.0)).unwrap();

    let id_mismatch = cid(21, 1);
    s.dispatch(ControlInput::down(size_ref, id_mismatch, 0, sz(ContactPhase::Down, Some(30.0)))).unwrap();
    let fb_up = ControlInput::Up { id: id_mismatch, action: Box::new(sz(ContactPhase::Up, Some(48.0))) };
    assert!(s.dispatch(ControlInput::double_tap(reset_ref, UiAction::ResetToolSetting { id: "size".into() }, Some(fb_up))).unwrap().control_admitted);
    assert!((s.state().brush.diameter - 48.0).abs() < 0.5, "tap mismatch commits fallback Up");

    let before_size = s.state().brush.diameter;
    let id_bad_up = cid(21, 2);
    let id_op = cid(22, 1);
    s.dispatch(ControlInput::down(op_ref, id_op, 0, lay_op(ContactPhase::Down, 1.0))).unwrap();
    s.dispatch(ControlInput::moved(id_op, lay_op(ContactPhase::Move, 0.5))).unwrap();
    s.dispatch(ControlInput::down(size_ref, id_bad_up, 0, sz(ContactPhase::Down, Some(before_size)))).unwrap();
    s.dispatch(ControlInput::moved(id_bad_up, sz(ContactPhase::Move, Some(72.0)))).unwrap();
    s.dispatch(ControlInput::up(id_bad_up, UiAction::ToolSettingContact { id: "opacity".into(), phase: ContactPhase::Up, value: Some(0.2), gesture_id: 0 })).unwrap();
    assert!((s.state().brush.diameter - before_size).abs() < 0.5, "malformed Up cancels and restores size");
    assert!(!s.has_active_contact(id_bad_up), "malformed Up does not leave ID open");
    assert!(s.has_active_contact(id_op), "malformed Up on BRUSH does not touch DRAWING edit");

    let id_stale_dt = cid(21, 3);
    s.dispatch(ControlInput::down(size_ref, id_stale_dt, 0, sz(ContactPhase::Down, Some(before_size)))).unwrap();
    s.dispatch(ControlInput::moved(id_stale_dt, sz(ContactPhase::Move, Some(66.0)))).unwrap();
    let stale_ref = crate::control_offers::ControlRef { revision: 999_999, surface: ControlSurface::Toolbar as u32, slot: 0 };
    let fb_stale = ControlInput::Up { id: id_stale_dt, action: Box::new(sz(ContactPhase::Up, Some(66.0))) };
    s.dispatch(ControlInput::double_tap(stale_ref, UiAction::ResetToolSetting { id: "size".into() }, Some(fb_stale))).unwrap();
    assert!((s.state().brush.diameter - before_size).abs() < 0.5, "stale DoubleTap cancels its owner");
    assert!(!s.has_active_contact(id_stale_dt));
    assert!(s.has_active_contact(id_op), "stale DoubleTap on BRUSH does not touch DRAWING edit");
    s.dispatch(ControlInput::up(id_op, lay_op(ContactPhase::Up, 0.5))).unwrap();
    assert!((s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity - 0.5).abs() < 1e-3);
}

#[test]
fn canvas_stroke_and_trial_handle_are_never_refused_by_held_controls() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface};
    use crate::session::test_support::Recorder;
    use crate::{
        CommandId, ContactPhase, EffectAction, NumericOperation, Platform,
        PointerButton, PointerKind, UiAction, UiInput, UiSession,
    };
    use layer_core::Point;
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let pen_ev = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: s.state().camera.revision,
        surface_position: Point { x, y: 120.0 }, pressure: if phase == PenPhase::Up { 0.0 } else { 0.6 },
        tilt_radians: [0.0, 0.0], twist_radians: 0.0, distance: 0.0, phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
    };

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        let layer_id = s.state().layer_tools.editing_layer.as_ref().unwrap().id;
        let lay_op = |phase, opacity| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity }) },
        };
        let op_ref = s.test_controls().find_action(ControlSurface::LayerProperties, &lay_op(ContactPhase::Down, 1.0)).unwrap();
        let target = s.engine().document().working.target.unwrap();
        let raster_before = s.engine().document().target_raster(target).unwrap().identity();
        let strokes_before = s.engine().metrics().committed_strokes;

        let id1 = cid(30, 1);
        s.dispatch(ControlInput::down(op_ref, id1, 0, lay_op(ContactPhase::Down, 1.0))).unwrap();
        s.dispatch(ControlInput::moved(id1, lay_op(ContactPhase::Move, 0.4))).unwrap();
        assert!((s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity - 0.4).abs() < 1e-3);

        s.pen(pen_ev(&s, 1, PenPhase::Down, 100.0));
        s.pen(pen_ev(&s, 2, PenPhase::Move, 140.0));
        s.pen(pen_ev(&s, 3, PenPhase::Up, 180.0));
        for f in 2..15 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        assert!(s.engine().metrics().committed_strokes > strokes_before, "pen stroke is never refused");
        assert_ne!(s.engine().document().target_raster(target).unwrap().identity(), raster_before);

        assert!(s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);
        for f in 15..25 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        let strokes_after = s.engine().metrics().committed_strokes;
        assert!(strokes_after > strokes_before);

        let opacity_after_lost = s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity;
        assert!((opacity_after_lost - 0.4).abs() < 1e-3);
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        for f in 25..35 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        let after_first_undo_raster = s.engine().document().target_raster(target).unwrap().identity();
        let after_first_undo_op = s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity;
        assert_ne!(after_first_undo_raster, raster_before, "first Undo leaves the stroke in the drawing");
        assert!((after_first_undo_op - 1.0).abs() < 1e-3, "first Undo reverts Layer Opacity alone");
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        for f in 35..45 { s.frame(f * 10_000_000, f * 10_000_000).unwrap(); }
        let after_second_undo_raster = s.engine().document().target_raster(target).unwrap().identity();
        let after_second_undo_op = s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity;
        assert_eq!(after_second_undo_raster, raster_before, "second Undo removes the stroke alone");
        assert!((after_second_undo_op - 1.0).abs() < 1e-3);

        let id2 = cid(30, 2);
        let op_ref2 = s.test_controls().find_action(ControlSurface::LayerProperties, &lay_op(ContactPhase::Down, 1.0)).unwrap();
        assert!(s.dispatch(ControlInput::down(op_ref2, id2, 0, lay_op(ContactPhase::Down, 0.7))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id2, lay_op(ContactPhase::Up, 0.7))).unwrap().control_admitted);
        assert!((s.state().layers.iter().find(|l| l.id == layer_id).unwrap().opacity - 0.7).abs() < 1e-3);
    }

    {
        let mut s = crate::session::test_support::session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "vignette".into() } }).unwrap();
        s.frame(2, 2).unwrap();
        let handle = s.filter_handle_overlay().expect("vignette trial handle").handles[0].logical;
        let (layer, prop_key) = s.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            crate::ToolOption::Property { layer, control, .. } if matches!(control.kind, crate::PropertyKind::Number { .. }) => {
                Some((*layer, control.key.clone()))
            }
            _ => None,
        }).expect("radial blur numeric property");
        let num = |phase, val: f64| UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Number {
                    layer,
                    key: prop_key.clone(),
                    operation: NumericOperation::Value { value: val },
                }),
            },
        };
        let strength_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &num(ContactPhase::Down, 0.0)).unwrap();

        let id1 = cid(31, 1);
        assert!(s.dispatch(ControlInput::down(strength_ref, id1, 0, num(ContactPhase::Down, 12.0))).unwrap().control_admitted);
        s.dispatch(ControlInput::moved(id1, num(ContactPhase::Move, 20.0))).unwrap();
        let moved_handle = [handle[0] + 40.0, handle[1] + 20.0];
        let ptr = |phase, position| UiInput::Pointer {
            id: 7, kind: PointerKind::Pen, button: PointerButton::Primary, phase, position, time_ns: 1_000_000,
        };
        assert!(s.input(ptr(ContactPhase::Down, handle)).unwrap().handled, "trial handle press on canvas is never refused");
        let id_blocked = cid(31, 2);
        assert!(!s.dispatch(ControlInput::down(strength_ref, id_blocked, 0, num(ContactPhase::Down, 5.0))).unwrap().control_admitted);
        s.input(ptr(ContactPhase::Move, moved_handle)).unwrap();
        s.input(ptr(ContactPhase::Up, moved_handle)).unwrap();
        let handle_after = s.filter_handle_overlay().expect("radial blur trial handle after").handles[0].logical;
        assert!((handle_after[0] - handle[0]).hypot(handle_after[1] - handle[1]) > 5.0, "handle moved on canvas");
        s.dispatch(ControlInput::lost(id1)).unwrap();
        let id3 = cid(31, 3);
        let strength_ref2 = s.test_controls().find_action(ControlSurface::SettingsBar, &num(ContactPhase::Down, 0.0)).unwrap();
        assert!(s.dispatch(ControlInput::down(strength_ref2, id3, 0, num(ContactPhase::Down, 15.0))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(id3, num(ContactPhase::Up, 15.0))).unwrap().control_admitted);
    }
}

#[test]
fn quick_mask_overlay_opacity_cancel_restores_value_and_releases_drawing_place() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface, EditPlaces};
    use crate::{CommandId, ContactPhase, EffectAction, NumericOperation, Platform, UiAction};
    use layer_core::EffectValue;

    let cid = |serial| ContactId::new(32, std::num::NonZeroU64::new(serial).unwrap());
    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    let mask_opacity = |s: &crate::UiSession<crate::session::test_support::Recorder>| {
        s.state().layer_properties.controls.iter().find_map(|c| {
            (c.key == "mask_opacity").then(|| match c.value {
                EffectValue::Number(v) => v,
                _ => panic!("expected numeric mask_opacity"),
            })
        }).expect("mask_opacity control")
    };
    assert!((mask_opacity(&s) - 0.5).abs() < 1e-3);

    let act = |phase, value| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::Number {
                layer: 0,
                key: "mask_opacity".into(),
                operation: NumericOperation::Value { value },
            }),
        },
    };
    let op_ref = s.test_controls().find_action(ControlSurface::LayerProperties, &act(ContactPhase::Down, 0.5)).unwrap();
    let id1 = cid(1);
    assert!(s.dispatch(ControlInput::down(op_ref, id1, 0, act(ContactPhase::Down, 0.35))).unwrap().control_admitted);
    assert!((mask_opacity(&s) - 0.35).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::moved(id1, act(ContactPhase::Move, 0.70))).unwrap().control_admitted);
    assert!((mask_opacity(&s) - 0.70).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::cancel(id1)).unwrap().control_admitted);

    assert!((mask_opacity(&s) - 0.5).abs() < 1e-3, "Cancel restores 50% overlay opacity");
    assert!(!s.has_active_contact(id1));
    assert!(!s.conflicts(EditPlaces::DRAWING), "Cancel clears Quick Mask gesture so DRAWING is idle");

    assert!(!s.dispatch(ControlInput::up(id1, act(ContactPhase::Up, 0.80))).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);
    assert!((mask_opacity(&s) - 0.5).abs() < 1e-3);

    let id2 = cid(2);
    let op_ref2 = s.test_controls().find_action(ControlSurface::LayerProperties, &act(ContactPhase::Down, 0.5)).unwrap();
    assert!(s.dispatch(ControlInput::down(op_ref2, id2, 0, act(ContactPhase::Down, 0.25))).unwrap().control_admitted);
    assert!((mask_opacity(&s) - 0.25).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::up(id2, act(ContactPhase::Up, 0.25))).unwrap().control_admitted);
    assert!((mask_opacity(&s) - 0.25).abs() < 1e-3);
}

#[test]
fn filter_trial_sigma_cancel_restores_value_keeps_trial_open_and_ignores_late_lost() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface};
    use crate::{ContactPhase, EffectAction, NumericOperation, Platform, UiAction};
    use layer_core::EffectValue;

    let cid = |serial| ContactId::new(33, std::num::NonZeroU64::new(serial).unwrap());
    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    s.frame(2, 2).unwrap();
    let sigma_of = |s: &crate::UiSession<crate::session::test_support::Recorder>| {
        s.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            crate::ToolOption::Property { layer, control, .. } if control.key == "sigma" => match control.value {
                EffectValue::Number(v) => Some((*layer, v)),
                _ => None,
            },
            _ => None,
        }).expect("sigma property")
    };
    let (layer, initial_sigma) = sigma_of(&s);
    let act = |phase, val: f64| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::Number {
                layer,
                key: "sigma".into(),
                operation: NumericOperation::Value { value: val },
            }),
        },
    };
    let sigma_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &act(ContactPhase::Down, 0.0)).unwrap();
    let id1 = cid(1);
    assert!(s.dispatch(ControlInput::down(sigma_ref, id1, 0, act(ContactPhase::Down, 6.0))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(id1, act(ContactPhase::Move, 14.0))).unwrap().control_admitted);
    s.frame(50, 50).unwrap();
    assert!((sigma_of(&s).1 - 14.0).abs() < 1e-3);

    assert!(s.dispatch(ControlInput::cancel(id1)).unwrap().control_admitted);
    assert!(s.state().settings_bar.as_ref().is_some_and(crate::CanvasBarView::is_trial));
    assert!((sigma_of(&s).1 - initial_sigma).abs() < 1e-3);
    assert!(!s.dispatch(ControlInput::lost(id1)).unwrap().control_admitted);
    assert!((sigma_of(&s).1 - initial_sigma).abs() < 1e-3);
}

#[test]
fn blur_leaves_held_size_and_wheel_alive_through_refused_strength_and_lost_ends() {
    use crate::control_offers::{ContactId, ControlInput, ControlSurface};
    use crate::{ColorAction, ColorContactKind, ColorContactScope, ColorWheelPart, ContactPhase, Platform, UiAction, UiInput};

    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let size_down = |v| UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: v, gesture_id: 0 };
    let str_down = |v| UiAction::ToolSettingContact { id: "opacity".into(), phase: ContactPhase::Down, value: v, gesture_id: 0 };
    let controls = s.test_controls();
    let size_ref = controls.find_action(ControlSurface::Toolbar, &size_down(None)).unwrap();
    let str_ref = controls.find_action(ControlSurface::Toolbar, &str_down(None)).unwrap();

    let id_size = cid(34, 1);
    let id_wheel = cid(35, 1);
    let id_str = cid(36, 1);
    let before_color = s.state().colors.definition();

    assert!(s.dispatch(ControlInput::down(size_ref, id_size, 0, size_down(None))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(id_size, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(46.0), gesture_id: 0 })).unwrap().control_admitted);
    let wheel_scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(id_wheel));
    s.dispatch(UiAction::ScopedColorContact {
        scope: wheel_scope,
        phase: ContactPhase::Down,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [85.0, 35.0], size: 120.0 }),
    }).unwrap();
    let moved_color = s.state().colors.definition();
    assert_ne!(moved_color, before_color);

    let opacity_before = s.state().brush.opacity;
    assert!(!s.dispatch(ControlInput::down(str_ref, id_str, 0, str_down(Some(0.25)))).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::up(id_str, UiAction::ToolSettingContact { id: "opacity".into(), phase: ContactPhase::Up, value: Some(0.25), gesture_id: 0 })).unwrap().control_admitted);
    assert!((s.state().brush.opacity - opacity_before).abs() < 1e-3);

    s.input(UiInput::Blur).unwrap();
    assert!(s.has_active_contact(id_size));
    assert!(s.has_active_contact(id_wheel));
    assert!((s.state().brush.diameter - 46.0).abs() < 0.5);
    assert_eq!(s.state().colors.definition(), moved_color);

    assert!(s.dispatch(ControlInput::lost(id_size)).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::lost(id_wheel)).unwrap().control_admitted);
    s.input(UiInput::Blur).unwrap();
    assert!((s.state().brush.diameter - 46.0).abs() < 0.5);
    assert_eq!(s.state().colors.definition(), moved_color);
    assert!(!s.dispatch(ControlInput::lost(id_size)).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::lost(id_wheel)).unwrap().control_admitted);

    let id_fresh = cid(34, 2);
    let size_ref2 = s.test_controls().find_action(ControlSurface::Toolbar, &size_down(None)).unwrap();
    assert!(s.dispatch(ControlInput::down(size_ref2, id_fresh, 0, size_down(Some(24.0)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(id_fresh, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(24.0), gesture_id: 0 })).unwrap().control_admitted);
    assert!((s.state().brush.diameter - 24.0).abs() < 0.5);
}

#[test]
fn delayed_refresh_rejects_duplicates_and_switched_vector_paths_and_publishes_active_contacts() {
    use crate::control_offers::{ControlSurface, Offer, Offers};
    use crate::snapshot::UiSnapshot;
    use crate::{ContactPhase, FigurePaint, FigureShape, LayerAction, LayerCanvasTool};
    use std::sync::Arc;

    let cid = |stream, serial| crate::ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let mut s = UiSession::blank_localized(
        Recorder::default(),
        [1400, 900],
        Platform::Gtk,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    s.set_host_attention(true);

    let publish = |s: &mut UiSession<Recorder>, prev: &UiSnapshot, seq: u64| {
        prev.publish_session(s, crate::UiChange { revision: s.state().revision, regions: crate::regions::ALL, ..Default::default() }, seq)
    };
    let tol_down = UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Down, value: Some(0.12), gesture_id: 0 };
    s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    let snap0 = UiSnapshot::from_state(s.state(), Default::default(), 0);
    let snap1 = publish(&mut s, &snap0, 1);
    let tol_ref = snap1.controls.refresh_action_ref(&snap1.controls, ControlSurface::ToolPanel, None, &tol_down).unwrap();

    let mut dup_controls = snap1.controls.clone();
    let tp = dup_controls.surfaces[ControlSurface::ToolPanel.index()].as_ref().unwrap().as_ref().clone();
    let mut entries = tp.entries.to_vec();
    let dup_entry: Offer = entries[tol_ref.slot as usize].clone();
    entries.push(dup_entry);
    let mut downs = tp.downs.to_vec();
    downs.push(crate::ControlRef { revision: tp.revision, surface: tp.surface, slot: (entries.len() - 1) as u32 });
    dup_controls.surfaces[ControlSurface::ToolPanel.index()] = Some(Arc::new(Offers {
        revision: tp.revision,
        surface: tp.surface,
        entries: entries.into_boxed_slice(),
        targets: tp.targets.clone(),
        downs: downs.into_boxed_slice(),
    }));
    assert!(
        dup_controls.refresh_action_ref(&snap1.controls, ControlSurface::ToolPanel, None, &tol_down).is_none(),
        "duplicate matching offers on equal revision must be rejected"
    );
    assert!(
        snap1.controls.refresh_action_ref(&dup_controls, ControlSurface::ToolPanel, None, &tol_down).is_none(),
        "duplicate captured offers on equal revision must be rejected"
    );

    let stroke_doc = |s: &mut UiSession<Recorder>, pts: &[[f32; 2]], base: u64| {
        let m = s.state().camera.document_to_surface();
        for (i, doc) in pts.iter().enumerate() {
            let ts = (base + i as u64) * 10_000_000;
            let pt = Point { x: m[0] * doc[0] + m[2] * doc[1] + m[4], y: m[1] * doc[0] + m[3] * doc[1] + m[5] };
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
            s.pen(PenEvent {
                device_id: 1, sequence: base + i as u64, timestamp_ns: ts,
                view_revision: s.state().camera.revision, surface_position: pt,
                pressure: 0.7, tilt_radians: [0., 0.], twist_radians: 0., distance: 0.,
                phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
            });
            s.frame(ts, ts).unwrap();
        }
    };
    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
    stroke_doc(&mut s, &[[140., 200.], [440., 200.]], 1);
    stroke_doc(&mut s, &[[140., 340.], [440., 340.]], 10);
    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    stroke_doc(&mut s, &[[290., 200.], [290., 200.]], 20);
    assert_eq!(s.state().canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPaths));
    let snap_a = publish(&mut s, &snap1, 2);
    let size_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(20.0), gesture_id: 0 };
    assert!(snap_a.controls.refresh_action_ref(&snap_a.controls, ControlSurface::ToolPanel, None, &size_down).is_some());
    assert!(snap_a.controls.refresh_action_ref(&snap_a.controls, ControlSurface::Toolbar, None, &size_down).is_some());

    stroke_doc(&mut s, &[[290., 340.], [290., 340.]], 30);
    let snap_b = publish(&mut s, &snap_a, 3);
    assert!(snap_b.controls.refresh_action_ref(&snap_a.controls, ControlSurface::ToolPanel, None, &size_down).is_none());
    assert!(snap_b.controls.refresh_action_ref(&snap_a.controls, ControlSurface::Toolbar, None, &size_down).is_none());
    assert!(snap_b.controls.refresh_action_ref(&snap_b.controls, ControlSurface::ToolPanel, None, &size_down).is_some());
    assert!(snap_b.controls.refresh_action_ref(&snap_b.controls, ControlSurface::Toolbar, None, &size_down).is_some());

    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    let base_snap = publish(&mut s, &snap_b, 10);
    let id1 = cid(91, 1);
    let sz_val = s.state().brush.diameter;
    let sz_ref = base_snap.controls.find_action(ControlSurface::Toolbar, &UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 }).unwrap();
    assert!(s.dispatch(ControlInput::down(sz_ref, id1, 0, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(sz_val + 8.0), gesture_id: 0 })).unwrap().control_admitted);
    let held_snap = publish(&mut s, &base_snap, 11);
    assert_eq!(held_snap.controls.active_contacts_seq, 11);
    assert!(held_snap.controls.active_contacts.contains(&id1));

    s.configure_workspace_manager(crate::ManagedWorkspace {
        id: "test".into(), name: "Painting".into(), baseline: s.durable_workspace().layout,
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
    }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::RenameLibrary { library: crate::LibraryKey::Main, name: "Desk".into() } }).unwrap();
    let up_action = ControlInput::up(id1, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(sz_val + 8.0), gesture_id: 0 });
    assert!(s.action_changes_active_contacts(&up_action));
    let up_same = s.dispatch(up_action).unwrap();
    assert_eq!(up_same.regions, 0, "sealed Up without a value change sets no BRUSH region");
    let sealed_snap = held_snap.publish_session(&mut s, up_same, 12);
    assert!(std::sync::Arc::ptr_eq(&sealed_snap.brush, &held_snap.brush), "sealed unchanged Up reuses brush Arc");
    assert_eq!(sealed_snap.controls.active_contacts_seq, 12);
    assert!(!sealed_snap.controls.active_contacts.contains(&id1), "sealed Up must remove id from active_contacts");
    assert!(s.has_active_contact(id1), "session still keeps the setting occupying its place until queued write runs");

    let mut s2 = UiSession::blank_localized(
        Recorder::default(),
        [1400, 900],
        Platform::Gtk,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    s2.set_host_attention(true);
    for act in [
        UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 },
        UiAction::BrushSettings { action: crate::BrushSettingsAction::Open },
        UiAction::BrushSettings { action: crate::BrushSettingsAction::Section { section: crate::BrushSettingsSection::Tip } },
        UiAction::SetToolSetting { id: "size".into(), value: 60.0 },
        UiAction::SetToolSetting { id: "roundness".into(), value: 0.28 },
    ] {
        s2.dispatch(act).unwrap();
    }
    let s2_base = UiSnapshot::from_state(s2.state(), Default::default(), 0);
    let bs_a = publish(&mut s2, &s2_base, 1);
    let an_down = UiAction::ToolSettingContact { id: "angle".into(), phase: ContactPhase::Down, value: Some(0.5), gesture_id: 0 };
    let sz_down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(120.0), gesture_id: 0 };
    let an_ref_a = bs_a.controls.find_action(ControlSurface::BrushSettings, &an_down).unwrap();
    let sz_ref_a = bs_a.controls.find_action(ControlSurface::BrushSettings, &sz_down).unwrap();
    let undo_ref_a = bs_a.controls.find_action(ControlSurface::BrushSettings, &UiAction::BrushSettings { action: crate::BrushSettingsAction::Undo }).unwrap();

    let aid1 = cid(92, 1);
    assert!(s2.dispatch(ControlInput::down(an_ref_a, aid1, 0, an_down.clone())).unwrap().control_admitted);
    let bs_held = publish(&mut s2, &bs_a, 2);
    assert_ne!(bs_held.controls.surface_revision(ControlSurface::BrushSettings), bs_a.controls.surface_revision(ControlSurface::BrushSettings));
    assert_eq!(bs_held.controls.find_action(ControlSurface::BrushSettings, &sz_down), Some(sz_ref_a), "surviving Down keeps canonical origin across Undo disappearing");
    assert!(bs_held.controls.has_ref(sz_ref_a));
    assert!(!bs_held.controls.has_ref(undo_ref_a), "disappeared Undo ref is no longer live");
    assert!(!s2.dispatch(ControlInput::down(sz_ref_a, cid(92, 2), 99, sz_down.clone())).unwrap().control_admitted, "wrong turn still rejected");
    let aid2 = cid(92, 3);
    assert!(s2.dispatch(ControlInput::down(sz_ref_a, aid2, 0, sz_down.clone())).unwrap().control_admitted, "second Down with original triple admitted at new slot index");
    assert!(s2.dispatch(ControlInput::up(aid1, UiAction::ToolSettingContact { id: "angle".into(), phase: ContactPhase::Up, value: Some(0.5), gesture_id: 0 })).unwrap().control_admitted);
    assert!(s2.dispatch(ControlInput::up(aid2, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(120.0), gesture_id: 0 })).unwrap().control_admitted);

    let show_angle = UiAction::BrushSettings { action: crate::BrushSettingsAction::ShowInToolPanel { setting: "angle".into() } };
    s2.dispatch(show_angle.clone()).unwrap();
    let tp_a = publish(&mut s2, &bs_held, 3);
    let tp_an_a = tp_a.controls.find_action(ControlSurface::ToolPanel, &an_down).unwrap();
    s2.dispatch(show_angle.clone()).unwrap();
    let tp_b = publish(&mut s2, &tp_a, 4);
    assert!(tp_b.controls.find_action(ControlSurface::ToolPanel, &an_down).is_none());
    assert!(!tp_b.controls.has_ref(tp_an_a));
    s2.dispatch(show_angle).unwrap();
    let tp_a2 = publish(&mut s2, &tp_b, 5);
    let tp_an_a2 = tp_a2.controls.find_action(ControlSurface::ToolPanel, &an_down).unwrap();
    assert_ne!(tp_an_a2, tp_an_a, "same-target A -> B -> A must break Down continuity and start fresh");
    assert!(tp_a2.controls.refresh_action_ref(&tp_a.controls, ControlSurface::ToolPanel, None, &an_down).is_none(), "A -> B -> A rejected by match_contact_down");
    assert!(!tp_a2.controls.has_ref(tp_an_a), "A -> B -> A rejected by has_ref");
    assert!(!s2.dispatch(ControlInput::down(tp_an_a, cid(92, 4), 0, an_down.clone())).unwrap().control_admitted, "A -> B -> A rejected at dispatch");
    assert!(s2.dispatch(ControlInput::down(tp_an_a2, cid(92, 5), 0, an_down.clone())).unwrap().control_admitted, "fresh ref after A -> B -> A admitted");
    let _ = s2.dispatch(ControlInput::cancel(cid(92, 5))).unwrap();

    s2.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
    let bs_p = publish(&mut s2, &tp_a2, 6);
    s2.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
    let bs_g2 = publish(&mut s2, &bs_p, 7);
    assert!(!bs_g2.controls.has_ref(an_ref_a), "preset A -> B -> A breaks Down continuity");
    assert!(!s2.dispatch(ControlInput::down(an_ref_a, cid(92, 6), 0, an_down.clone())).unwrap().control_admitted);

    let an_ref_g2 = bs_g2.controls.find_action(ControlSurface::BrushSettings, &an_down).unwrap();
    s2.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Close }).unwrap();
    let bs_closed = publish(&mut s2, &bs_g2, 8);
    s2.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    let bs_reopened = publish(&mut s2, &bs_closed, 9);
    assert!(!bs_reopened.controls.has_ref(an_ref_g2), "close/reopen breaks Down continuity");
    assert!(!s2.dispatch(ControlInput::down(an_ref_g2, cid(92, 7), 0, an_down)).unwrap().control_admitted, "pre-close Down rejected after reopen");
}
