use ctk_scene::{
    ClipTree, DisplayList, DrawCmd, EffectId, EffectTree, HitTestRegions, Radii, Rect,
    SceneTransaction, ScrollId, ScrollTree, ShapeKind, Size, TransformId, TransformTree,
};

use crate::{
    CaptureAction, CompositorMotionState, EventResponse, InputDispatcher, MouseButton,
    PointerEvent, PointerPhase, PointerSource, ScrollController, ScrollKey, ScrollView,
    SliderController, SliderGroup, SliderHit, ThemeMetrics, slider_thumb_offset,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    PanelA,
    PanelB,
}

#[test]
fn input_dispatcher_releases_capture_on_cancel_leave_and_popup_open() {
    let mut disp: InputDispatcher<Owner> = InputDispatcher::new();
    let mut cancelled = Vec::new();

    let down_a = PointerEvent {
        source: PointerSource::Touch { id: 1 },
        phase: PointerPhase::Down,
        pos: [20.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 1_000_000,
    };
    let r1 = disp.dispatch_pointer::<&str, _, _>(
        down_a,
        |_| Some(Owner::PanelA),
        |owner, ev| {
            assert_eq!(owner, Owner::PanelA);
            assert_eq!(ev.phase, PointerPhase::Down);
            EventResponse {
                consumed: true,
                capture: CaptureAction::Request,
                ..Default::default()
            }
        },
    );
    assert!(r1.consumed);
    assert!(disp.has_capture());
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let second_touch = PointerEvent {
        source: PointerSource::Touch { id: 2 },
        phase: PointerPhase::Down,
        pos: [200.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 2_000_000,
    };
    let r_ignored = disp.dispatch_pointer::<&str, _, _>(
        second_touch,
        |_| Some(Owner::PanelB),
        |_, _| panic!("secondary touch must not steal active touch capture"),
    );
    assert!(!r_ignored.consumed);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let cancel_a = PointerEvent {
        source: PointerSource::Touch { id: 1 },
        phase: PointerPhase::Cancel,
        pos: [30.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 3_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        cancel_a,
        |_| None,
        |owner, ev| {
            cancelled.push((owner, ev.phase));
            EventResponse {
                consumed: true,
                ..Default::default()
            }
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(cancelled, vec![(Owner::PanelA, PointerPhase::Cancel)]);

    let down_b = PointerEvent {
        source: PointerSource::Touch { id: 3 },
        phase: PointerPhase::Down,
        pos: [200.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 4_000_000,
    };
    let r_b = disp.dispatch_pointer::<&str, _, _>(
        down_b,
        |_| Some(Owner::PanelB),
        |owner, _| {
            assert_eq!(owner, Owner::PanelB);
            EventResponse {
                consumed: true,
                capture: CaptureAction::Request,
                ..Default::default()
            }
        },
    );
    assert!(r_b.consumed);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelB));

    let leave = PointerEvent {
        source: PointerSource::Mouse {
            button: MouseButton::Primary,
        },
        phase: PointerPhase::Leave,
        pos: [0.0, 0.0],
        viewport: [800.0, 600.0],
        now_ns: 5_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        leave,
        |_| None,
        |owner, ev| {
            cancelled.push((owner, ev.phase));
            EventResponse::default()
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(cancelled.last(), Some(&(Owner::PanelB, PointerPhase::Leave)));

    let down_mouse = PointerEvent {
        source: PointerSource::Mouse {
            button: MouseButton::Primary,
        },
        phase: PointerPhase::Down,
        pos: [20.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 6_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        down_mouse,
        |_| Some(Owner::PanelA),
        |_, _| EventResponse {
            consumed: true,
            capture: CaptureAction::Request,
            ..Default::default()
        },
    );
    assert!(disp.has_capture());
    let _ = disp.on_popup_opened::<&str>(|owner| {
        cancelled.push((owner, PointerPhase::Cancel));
        EventResponse::default()
    });
    assert!(!disp.has_capture());
    assert_eq!(cancelled.last(), Some(&(Owner::PanelA, PointerPhase::Cancel)));
}

#[test]
fn slider_controller_tracks_optimistic_value_and_reconciles_by_seq() {
    let mut ctrl: SliderController<u32> = SliderController::new();
    let track = Rect::new(10.0, 20.0, 200.0, 6.0);
    let tx = TransformId(7);

    let (v0, off0) = ctrl.begin_drag(1, tx, track, false, 0.5, [110.0, 23.0], |f| (f, f));
    assert!((v0 - 0.5).abs() < 1e-4);
    assert!((off0[0] - 100.0).abs() < 1e-3);
    assert!(ctrl.has_active());

    let mv = ctrl
        .move_drag([160.0, 23.0], |_, _, f| (f, f))
        .expect("move updates value");
    assert!((mv.1 - 0.75).abs() < 1e-4);
    assert!((mv.3[0] - 150.0).abs() < 1e-3);

    let up = ctrl
        .end_drag([160.0, 23.0], 5, |_, _, f| (f, f))
        .expect("end drag");
    assert_eq!(up.2, tx);
    assert!(ctrl.has_active());
    assert!(!ctrl.is_dragging());
    assert!(!ctrl.reconcile(4));
    assert!(ctrl.has_active());
    assert!(ctrl.reconcile(5));
    assert!(!ctrl.has_active());

    let _ = ctrl.begin_drag(2, tx, track, false, 0.25, [110.0, 23.0], |f| (f, f));
    let cancelled = ctrl.cancel_drag().expect("cancel drag");
    assert_eq!(cancelled.0, 2);
    assert!((cancelled.1 - 0.25).abs() < 1e-4);
    assert!(!ctrl.has_active());
}

#[test]
fn scroll_controller_arbitrates_tap_vs_drag_and_launches_fling() {
    let mut scroll: ScrollController<&str> = ScrollController::new(ScrollKey(42));
    let tx = TransformId(9);

    let down = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 100.0], 1_000_000, Some("tap"));
    assert!(down.consumed);
    let small = scroll.move_drag([50.0, 98.0], 5_000_000);
    assert!(small.compositor_override.is_none());
    let up = scroll.end_drag(10_000_000);
    assert_eq!(up.messages, vec!["tap"]);
    assert!(up.start_scroll_fling.is_none());

    let _ = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 200.0], 20_000_000, Some("tap"));
    let mv = scroll.move_drag([50.0, 140.0], 36_000_000);
    assert_eq!(mv.compositor_override, Some((tx, [0.0, -60.0])));
    let up_fling = scroll.end_drag(40_000_000);
    assert!(up_fling.messages.is_empty());
    assert!(up_fling.start_scroll_fling.is_some());

    let _ = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 200.0], 50_000_000, None);
    let cancel = scroll.cancel_drag();
    assert_eq!(cancel.clear_compositor_override, Some(tx));
    assert!(!scroll.has_active_drag());
}

#[test]
fn motion_bounds_include_descendant_transforms_for_nested_sliders_and_scrolls() {
    let mut transforms = TransformTree::new();
    let group_tx = transforms.push(Some(TransformId(0)), [0.0, 0.0], [1.0, 1.0]);
    let scroll_tx = transforms.push(Some(group_tx), [0.0, -10.0], [1.0, 1.0]);
    let track = Rect::new(100.0, 100.0, 120.0, 6.0);
    let thumb_tx = transforms.push(
        Some(scroll_tx),
        slider_thumb_offset(track, false, 0.5),
        [1.0, 1.0],
    );
    transforms.resolve();

    let mut list = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let thumb_r = Rect::new(track.x - 7.0, track.y - 4.0, 14.0, 14.0);
    list.push(DrawCmd::QuadSdf {
        rect: thumb_r,
        radii: Radii::uniform(7.0),
        shape: ShapeKind::Circle,
        fill: [1.0, 1.0, 1.0, 1.0],
        border_color: [0.0, 0.0, 0.0, 1.0],
        border_width: 1.0,
        transform: thumb_tx,
        clip: None,
        effect: EffectId(0),
    });
    let before = list.commands[0].world_bounds(&transforms);

    let mut scene = SceneTransaction {
        display_list: list,
        transforms,
        clips: ClipTree::new(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: false,
    };

    let mut motion = CompositorMotionState::new();
    motion.set_local_offset(group_tx, [45.0, 25.0]);
    let step = motion.apply_and_step(1_000_000, &mut scene);
    assert!(step.changed);
    let after = scene.display_list.commands[0].world_bounds(&scene.transforms);
    assert!((after.x - (before.x + 45.0)).abs() < 0.01);
    assert!((after.y - (before.y + 25.0)).abs() < 0.01);
    let union_dirty = step
        .dirty_rects
        .iter()
        .copied()
        .fold(Rect::ZERO, Rect::union);
    assert!(union_dirty.contains([before.x + 1.0, before.y + 1.0]));
    assert!(union_dirty.contains([after.x + 1.0, after.y + 1.0]));

    let theme = ThemeMetrics::DEFAULT;
    assert!(theme.shadow_bounds(track, true).width > theme.shadow_bounds(track, false).width);
}

#[test]
fn slider_group_and_scroll_view_handle_pointer_and_cancel_cleanly() {
    let mut group: SliderGroup<u32, (f32, f32)> = SliderGroup::with_filter(|id| *id < 10);
    assert!(group.accepts(&1));
    assert!(!group.accepts(&10));
    let track = Rect::new(20.0, 20.0, 200.0, 8.0);
    let tx = TransformId(7);
    let meta = (0.0_f32, 100.0_f32);
    let mut seq = 1u64;
    let down_ev = PointerEvent {
        source: PointerSource::Mouse { button: MouseButton::Primary },
        phase: PointerPhase::Down,
        pos: [120.0, 24.0],
        viewport: [400.0, 400.0],
        now_ns: 1_000_000,
    };
    let resp = group
        .handle_pointer(
            &down_ev,
            Some(SliderHit { id: &1, transform_id: tx, track, vertical: false, value: 20.0, meta: &meta }),
            || { let s = seq; seq += 1; s },
            |(lo, hi), _, frac| (lo + (hi - lo) * frac, frac),
            |id, phase, v| (*id, phase, v),
        )
        .expect("slider down");
    assert_eq!(resp.capture, CaptureAction::Request);
    assert_eq!(resp.messages, vec![(1, PointerPhase::Down, 50.0)]);
    assert!(group.is_dragging());

    let cancel_ev = PointerEvent { phase: PointerPhase::Cancel, ..down_ev };
    let cancel = group
        .handle_pointer(
            &cancel_ev,
            None,
            || 0,
            |_, v, f| (v, f),
            |id, phase, v| (*id, phase, v),
        )
        .expect("slider cancel");
    assert_eq!(cancel.capture, CaptureAction::Release);
    assert_eq!(cancel.clear_compositor_override, Some(tx));
    assert_eq!(cancel.messages, vec![(1, PointerPhase::Cancel, 20.0)]);
    assert!(!group.has_active());

    let mut scroll: ScrollView<u32> = ScrollView::new(ScrollKey(9));
    let tap_down = scroll.handle_pointer(&down_ev, Some((ScrollId(2), TransformId(8), 200.0)), Some(42));
    assert_eq!(tap_down.capture, CaptureAction::Request);
    let tap_up = scroll.handle_pointer(&PointerEvent { phase: PointerPhase::Up, ..down_ev }, None, None);
    assert_eq!(tap_up.capture, CaptureAction::Release);
    assert_eq!(tap_up.messages, vec![42]);
}
