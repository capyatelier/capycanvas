use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, ClipTree, CursorIcon, DisplayList, DrawCmd, EffectId, EffectTree, GlassMode,
    HitTestRegions, Radii, Rect, SceneTransaction, ScrollNode, ScrollTree, ShapeKind, Size,
    SyncedScrollOffset, TextAlign, TransformId, TransformTree,
};

use crate::dispatch::{CaptureAction, Effect, InputDispatcher};
use crate::hit::{HitEntry, HitShape};
use crate::{
    BuildInputs, CaptureTransition, Component, Components, CompositorMotionState, MouseButton,
    OwnedHits, PaintCtx, PointerEvent, PointerPhase, PointerSource, RetainedSubtree, RoutedHit,
    ScrollAreaKey, ScrollHitOffset, ScrollView, SliderController, SliderGroup, SliderHit,
    SubtreeBuilder, SubtreeSpliceTarget, SubtreeTransform, TOOLTIP_DELAY_NS, Tokens, Update,
    rect_bits, slider_thumb_offset,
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

    let down_a = PointerEvent::touch(1, PointerPhase::Down, [20.0, 20.0], [800.0, 600.0], 1_000_000);
    let (r1, tr1) = disp.dispatch_pointer::<&str>(
        &down_a, Some(Owner::PanelA), false,
        |owner, _, ev| {
            assert_eq!(owner, Owner::PanelA);
            assert_eq!(ev.phase, PointerPhase::Down);
            Update::consumed().with_capture()
        },
    );
    assert!(r1.consumed);
    assert_eq!(tr1, crate::CaptureTransition::Started(PointerSource::Touch { id: 1 }, crate::CaptureCursorPolicy::PressedTarget));
    assert!(disp.has_capture());
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let second_touch =
        PointerEvent::touch(2, PointerPhase::Down, [200.0, 20.0], [800.0, 600.0], 2_000_000);
    let (r_ignored, tr_ign) = disp.dispatch_pointer::<&str>(
        &second_touch, Some(Owner::PanelB), false,
        |_, _, _| panic!("secondary touch must not steal active touch capture"),
    );
    assert!(!r_ignored.consumed);
    assert_eq!(tr_ign, crate::CaptureTransition::Unchanged);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let second_up =
        PointerEvent::touch(2, PointerPhase::Up, [200.0, 20.0], [800.0, 600.0], 2_500_000);
    let (r_up2, tr_up2) = disp.dispatch_pointer::<&str>(
        &second_up, None, false,
        |_, _, _| panic!("second finger Up must not reach active touch owner"),
    );
    assert!(!r_up2.consumed);
    assert_eq!(tr_up2, crate::CaptureTransition::Unchanged);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let cancel_a =
        PointerEvent::touch(1, PointerPhase::Cancel, [30.0, 20.0], [800.0, 600.0], 3_000_000);
    let (_, tr_c) = disp.dispatch_pointer::<&str>(
        &cancel_a, None, false,
        |owner, _, ev| {
            cancelled.push((owner, ev.phase, ev.source));
            Update::consumed()
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(tr_c, crate::CaptureTransition::Cancelled(PointerSource::Touch { id: 1 }));
    assert_eq!(
        cancelled,
        vec![(Owner::PanelA, PointerPhase::Cancel, PointerSource::Touch { id: 1 })]
    );

    let down_b = PointerEvent::touch(3, PointerPhase::Down, [200.0, 20.0], [800.0, 600.0], 4_000_000);
    let (r_b, _) = disp.dispatch_pointer::<&str>(
        &down_b, Some(Owner::PanelB), false,
        |owner, _, _| {
            assert_eq!(owner, Owner::PanelB);
            Update::consumed().with_capture()
        },
    );
    assert!(r_b.consumed);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelB));

    let leave = PointerEvent::touch(3, PointerPhase::Leave, [0.0, 0.0], [800.0, 600.0], 5_000_000);
    let _ = disp.dispatch_pointer::<&str>(
        &leave, None, false,
        |owner, _, ev| {
            cancelled.push((owner, ev.phase, ev.source));
            Update::ignored()
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(
        cancelled.last(),
        Some(&(Owner::PanelB, PointerPhase::Leave, PointerSource::Touch { id: 3 }))
    );

    let down_mouse = PointerEvent::mouse(
        MouseButton::Primary,
        PointerPhase::Down,
        [20.0, 20.0],
        [800.0, 600.0],
        6_000_000,
    );
    let _ = disp.dispatch_pointer::<&str>(
        &down_mouse, Some(Owner::PanelA), false,
        |_, _, _| Update::consumed().with_capture(),
    );
    assert!(disp.has_capture());

    let middle_up = PointerEvent::mouse(
        MouseButton::Middle,
        PointerPhase::Up,
        [25.0, 20.0],
        [800.0, 600.0],
        6_500_000,
    );
    let (_, tr_mid) = disp.dispatch_pointer::<&str>(
        &middle_up, None, false,
        |_, _, _| panic!("middle mouse Up must not terminate primary mouse capture"),
    );
    assert_eq!(tr_mid, crate::CaptureTransition::Unchanged);
    assert!(disp.has_capture());

    let _ = disp.on_popup_opened::<&str>(7_000_000, |owner, ev| {
        cancelled.push((owner, ev.phase, ev.source));
        Update::ignored()
    });
    assert!(!disp.has_capture());
    assert_eq!(
        cancelled.last(),
        Some(&(
            Owner::PanelA,
            PointerPhase::Cancel,
            PointerSource::Mouse { button: MouseButton::Primary },
        ))
    );
}

#[test]
fn slider_controller_tracks_optimistic_value_and_reconciles_by_seq() {
    let mut ctrl: SliderController<u32> = SliderController::new();
    let track = Rect::new(10.0, 20.0, 200.0, 6.0);

    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let ev = |phase, pos| PointerEvent::from_source(mouse, phase, pos, [400.0, 100.0], 1);
    let p1 = crate::PressId::alloc(mouse);
    let d1 = ev(PointerPhase::Down, [110.0, 23.0]);
    let (drag, fill) = crate::component::TrackDrag::begin(track, false, false, &d1);
    let v0 = ctrl.begin_drag(p1, 1, 0.5, fill, drag, |f| f);
    assert!((v0 - 0.5).abs() < 1e-4);
    assert!(ctrl.has_active());

    let mv = ctrl
        .move_drag(p1, &ev(PointerPhase::Move, [160.0, 23.0]), |_, _, f| f)
        .expect("move updates value");
    assert!((mv.1 - 0.75).abs() < 1e-4);

    let up = ctrl
        .end_drag(p1, &ev(PointerPhase::Up, [160.0, 23.0]), 5, |_, _, f| f)
        .expect("end drag");
    assert!((up.1 - 0.75).abs() < 1e-4);
    assert!(ctrl.has_active());
    assert!(!ctrl.is_dragging());
    assert!(!ctrl.reconcile(4));
    assert!(ctrl.has_active());
    assert!(ctrl.reconcile(5));
    assert!(!ctrl.has_active());

    let p2 = crate::PressId::alloc(mouse);
    let (drag2, fill2) = crate::component::TrackDrag::begin(track, false, false, &d1);
    let _ = ctrl.begin_drag(p2, 2, 0.25, fill2, drag2, |f| f);
    let cancelled = ctrl.cancel_press(p2).expect("cancel drag");
    assert_eq!(cancelled.0, 2);
    assert!((cancelled.1 - 0.25).abs() < 1e-4);
    assert!(!ctrl.has_active());
}

#[test]
fn update_merge_keeps_every_effect_in_emission_order() {
    let area = ScrollAreaKey(9);
    let mut update = Update::<()>::consumed().with_effect(Effect::CancelFling(area));
    update.merge(Update::consumed().with_effect(Effect::ScrollTo(area, 2.0)));
    assert_eq!(update.effects_vec(), vec![Effect::CancelFling(area), Effect::ScrollTo(area, 2.0)]);
}

struct ScrollChainComp {
    scroll: ScrollView,
}

impl Component for ScrollChainComp {
    type Key = u8;
    type Target = u8;
    type Msg = ();
    type BuildCtx<'a> = ();
    type EventCtx<'a> = crate::ScrollBinding;

    fn key(&self) -> u8 { 0 }
    fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
    fn scroll_area(ctx: &Self::EventCtx<'_>, target: &u8) -> Option<crate::ScrollBinding> {
        (*target == 1).then_some(*ctx)
    }
    fn scroll_view<'a, 'b>(&'a mut self, _: &'a mut Self::EventCtx<'b>, target: &u8) -> Option<&'a mut ScrollView> {
        (*target == 1).then_some(&mut self.scroll)
    }
}

pub(crate) struct ScrollChainHarness {
    components: Components<ScrollChainComp>,
    hits: OwnedHits<u8, u8>,
    binding: crate::ScrollBinding,
}

impl ScrollChainHarness {
    pub(crate) fn new(key: ScrollAreaKey, binding: crate::ScrollBinding, start_offset: f32) -> Self {
        Self::with_hit_rect(key, binding, binding.viewport_rect, start_offset)
    }

    pub(crate) fn with_hit_rect(key: ScrollAreaKey, binding: crate::ScrollBinding, hit_rect: Rect, start_offset: f32) -> Self {
        let mut scroll = ScrollView::new(key);
        scroll.on_binding(binding, crate::LayoutPhase::Stable);
        scroll.sync_offset(start_offset, Some(binding.max_scroll_y));
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(ScrollChainComp { scroll });
        let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push_scroll_viewport(hit_rect, binding.scroll_id, 0, 1);
        Self { components, hits, binding }
    }

    pub(crate) fn route(&mut self, ev: PointerEvent) -> (Update<()>, CaptureTransition) {
        self.route_with_scrolls(ev, &[])
    }

    pub(crate) fn route_with_scrolls(&mut self, ev: PointerEvent, scrolls: &[ScrollHitOffset]) -> (Update<()>, CaptureTransition) {
        let hit = matches!(ev.phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| {
                self.hits
                    .hit_test_owned_for(ev.pos, ev.source)
                    .map(|(_, owner, target, rect)| (RoutedHit { owner, target: *target }, rect))
            })
            .flatten();
        self.components.route_mounted_pointer(&mut self.binding, &self.hits, scrolls, ev, hit)
    }

    pub(crate) fn cancel_now(&mut self, now_ns: u64) -> (Update<()>, CaptureTransition) {
        self.components.cancel_capture_now(&mut self.binding, now_ns)
    }

    pub(crate) fn wheel(&mut self, input: &crate::ScrollInput) -> Option<Update<()>> {
        self.components.route_wheel(&mut self.binding, &self.hits, &[], input)
    }

    pub(crate) fn scroll(&self) -> &ScrollView {
        &self.components.get(&0).unwrap().scroll
    }

    pub(crate) fn has_capture(&self) -> bool {
        self.components.has_capture()
    }
}

#[test]
fn scroll_controller_arbitrates_tap_vs_drag_and_launches_fling() {
    let area = ScrollAreaKey(42);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let mut scrolls = ScrollTree::new();
    let sid = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 600.0),
        viewport_size: Size::new(200.0, 200.0),
        transform: tx,
    });
    let binding = crate::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id: sid,
        transform_id: tx,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        max_scroll_y: 400.0,
        axis: contact_gestures::Axis::Vertical,
    };
    let mut harness = ScrollChainHarness::with_hit_rect(area, binding, Rect::new(0.0, 0.0, 200.0, 250.0), 0.0);

    let (down, _) = harness.route(PointerEvent::touch(1, PointerPhase::Down, [50.0, 100.0], [200.0; 2], 1_000_000));
    assert!(down.consumed);
    assert!(down.effects_vec().is_empty());
    let (small, _) = harness.route(PointerEvent::touch(1, PointerPhase::Move, [50.0, 98.0], [200.0; 2], 5_000_000));
    assert!(small.effects_vec().is_empty());
    let (up, _) = harness.route(PointerEvent::touch(1, PointerPhase::Up, [50.0, 98.0], [200.0; 2], 10_000_000));
    assert!(up.intents_vec().is_empty());
    assert!(!up.effects_iter().any(|e| matches!(e, Effect::StartFling(_))));

    let _ = harness.route(PointerEvent::touch(1, PointerPhase::Down, [50.0, 200.0], [200.0; 2], 20_000_000));
    let (mv, _) = harness.route(PointerEvent::touch(1, PointerPhase::Move, [50.0, 140.0], [200.0; 2], 36_000_000));
    assert_eq!(mv.effects_vec(), vec![Effect::ScrollTo(area, 60.0)]);
    let (up_fling, _) = harness.route(PointerEvent::touch(1, PointerPhase::Up, [50.0, 140.0], [200.0; 2], 40_000_000));
    assert!(up_fling.intents_vec().is_empty());
    let Some(Effect::StartFling(fling)) = up_fling.effects_iter().last().cloned() else { panic!("scroll fling") };
    assert_eq!(fling.key, area);
    assert_eq!(fling.scroll_id, sid);

    let _ = harness.route(PointerEvent::touch(1, PointerPhase::Down, [50.0, 200.0], [200.0; 2], 50_000_000));
    let _ = harness.route(PointerEvent::touch(1, PointerPhase::Move, [50.0, 180.0], [200.0; 2], 58_000_000));
    assert!(harness.scroll().has_active_drag());
    let (cancel, _) = harness.cancel_now(60_000_000);
    assert!(cancel.effects_vec().is_empty());
    assert!(!harness.scroll().has_active_drag());
    assert!(!harness.has_capture());
}

#[test]
fn touch_scroll_velocity_follows_device_times_when_moves_arrive_in_one_ui_tick() {
    let area = ScrollAreaKey(43);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let mut scrolls = ScrollTree::new();
    let sid = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 2000.0),
        viewport_size: Size::new(200.0, 200.0),
        transform: tx,
    });
    let binding = crate::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id: sid,
        transform_id: tx,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        max_scroll_y: 1800.0,
        axis: contact_gestures::Axis::Vertical,
    };
    let touch = |phase, y: f32, device_ms: u64, ui_ms: u64| PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [50.0, y], [200.0, 200.0], ui_ms * 1_000_000)
        .with_device_ns(device_ms * 1_000_000);
    let fling = |update: Update<()>| update.effects_iter().find_map(|effect| match effect { Effect::StartFling(fling) => Some(fling.velocity_y), _ => None });
    for (lift_ms, expected) in [(88, Some(500.0)), (200, None)] {
        let mut harness = ScrollChainHarness::with_hit_rect(area, binding, Rect::new(0.0, 0.0, 200.0, 400.0), 0.0);
        let _ = harness.route(touch(PointerPhase::Down, 300.0, 0, 0));
        for step in 1..=10u64 {
            let _ = harness.route(touch(PointerPhase::Move, 300.0 - 4.0 * step as f32, 8 * step, 50));
        }
        let up = fling(harness.route(touch(PointerPhase::Up, 260.0, lift_ms, 50 + lift_ms)).0);
        match expected {
            Some(velocity) => assert!(up.is_some_and(|v| (v - velocity).abs() < 1.0), "a 500 px/s finger flings at its own speed, not its dispatch burst: {up:?}"),
            None => assert_eq!(up, None, "a finger that stopped before lifting does not fling"),
        }
    }
}

pub(crate) fn eased_out(travel: f32, duration_ms: f32, t_ms: f32) -> f32 { travel * (1.0 - (1.0 - (t_ms / duration_ms).min(1.0)).powi(3)) }

pub(crate) type SlowingDrag = (&'static str, fn(f32) -> f32, f32);

pub(crate) const SLOWING_TO_REST: [SlowingDrag; 3] = [
    ("ease-out 60 pt in 48 ms", |t| eased_out(60.0, 48.0, t), 48.0),
    ("exp decay 60 pt, tau 12 ms", |t| 60.0 * (1.0 - (-t / 12.0).exp()), 48.0),
    ("ease-out 120 pt in 120 ms", |t| eased_out(120.0, 120.0, t), 120.0),
];

#[test]
fn a_touch_scroll_that_slows_to_rest_before_the_lift_never_flings_backwards_and_a_steady_flick_keeps_its_speed() {
    let area = ScrollAreaKey(45);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let mut scrolls = ScrollTree::new();
    let sid = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 20_000.0),
        viewport_size: Size::new(200.0, 200.0),
        transform: tx,
    });
    let binding = crate::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id: sid,
        transform_id: tx,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        max_scroll_y: 19_800.0,
        axis: contact_gestures::Axis::Vertical,
    };
    let touch = |phase, y: f32, device_us: u64| PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [50.0, y], [200.0, 200.0], device_us * 1_000)
        .with_device_ns(device_us * 1_000);
    let fling_after = |path: &dyn Fn(f32) -> f32, duration: f32, frame_us: u64, still: u64| {
        let mut harness = ScrollChainHarness::with_hit_rect(area, binding, Rect::new(0.0, 0.0, 200.0, 1200.0), 0.0);
        let _ = harness.route(touch(PointerPhase::Down, 1000.0, 1_000_000));
        let (mut t_us, mut moved) = (0u64, 0.0);
        while (t_us + frame_us) as f32 / 1000.0 <= duration + 0.01 {
            t_us += frame_us;
            moved = path(t_us as f32 / 1000.0);
            let _ = harness.route(touch(PointerPhase::Move, 1000.0 - moved, 1_000_000 + t_us));
        }
        for _ in 0..still {
            t_us += frame_us;
            let _ = harness.route(touch(PointerPhase::Move, 1000.0 - moved, 1_000_000 + t_us));
        }
        let (up, _) = harness.route(touch(PointerPhase::Up, 1000.0 - moved, 1_000_000 + t_us + 4_000));
        up.effects_iter().find_map(|effect| match effect { Effect::StartFling(fling) => Some(fling.velocity_y), _ => None })
    };
    for frame_us in [8_333u64, 16_667] {
        let hz = 1e6 / frame_us as f64;
        for still in 0..=2 {
            for (name, path, duration) in SLOWING_TO_REST {
                let fling = fling_after(&path, duration, frame_us, still);
                assert!(fling.is_none_or(|v| v > 0.0), "{name} at {hz:.0} Hz, {still} still moves: a finger that moved one way flings that way or not at all, not {fling:?}");
            }
            for speed in [300.0f32, 1000.0, 2500.0] {
                let fling = fling_after(&|t| speed * t / 1000.0, 96.0, frame_us, still);
                assert!(fling.is_none_or(|v| v > 0.0), "{speed} pt/s at {hz:.0} Hz, {still} still moves: never backwards, not {fling:?}");
                assert!(still > 0 || fling.is_some_and(|v| (v - speed).abs() < 0.5), "{speed} pt/s at {hz:.0} Hz: a steady flick flings at its own speed, not {fling:?}");
            }
        }
    }
}

#[test]
fn a_touch_scroll_flick_faster_than_8000_pt_per_s_is_bounded_once_and_coasts_androids_distance() {
    let area = ScrollAreaKey(44);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let mut scrolls = ScrollTree::new();
    let sid = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 40_200.0),
        viewport_size: Size::new(200.0, 200.0),
        transform: tx,
    });
    let binding = crate::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id: sid,
        transform_id: tx,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        max_scroll_y: 40_000.0,
        axis: contact_gestures::Axis::Vertical,
    };
    let touch = |phase, y: f32, ms: u64| PointerEvent::touch(1, phase, [50.0, y], [200.0, 200.0], ms * 1_000_000);
    let mut harness = ScrollChainHarness::with_hit_rect(area, binding, Rect::new(0.0, 0.0, 200.0, 1200.0), 0.0);
    let _ = harness.route(touch(PointerPhase::Down, 1000.0, 0));
    for step in 1..=6u64 {
        let _ = harness.route(touch(PointerPhase::Move, 1000.0 - 100.0 * step as f32, 10 * step));
    }
    let (up, _) = harness.route(touch(PointerPhase::Up, 400.0, 66));
    let fling = up.effects_iter().find_map(|effect| match effect { Effect::StartFling(fling) => Some(*fling), _ => None }).expect("a flick coasts");
    assert_eq!(fling.velocity_y, 8000.0, "a 10000 pt/s flick is bounded to 8000 pt/s");
    assert!((fling.settle.target() - 600.0 - 7186.363).abs() < 0.01, "and coasts 7186.36 pt: {}", fling.settle.target() - 600.0);
}

#[test]
fn presented_scroll_moves_hit_offset_and_descendant_pixels_together() {
    let mut transforms = TransformTree::new();
    let group_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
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
        effect: EffectId::ROOT,
    });
    let before = list.commands[0].world_bounds(&transforms);

    let mut scene = SceneTransaction {
        display_list: Arc::new(list),
        transforms,
        clips: ClipTree::new(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: false,
    };

    let mut motion = CompositorMotionState::new();
    let scroll = scene.scrolls.push(ScrollNode { transform: scroll_tx, offset: SyncedScrollOffset::new([0.0, 10.0]),
        content_size: Size::new(200.0, 400.0), viewport_size: Size::new(200.0, 200.0) });
    motion.set_scroll_offset(scroll, 35.0);
    let step = motion.apply_and_step(1_000_000, &mut scene);
    assert!(step.changed);
    let after = scene.display_list.commands[0].world_bounds(&scene.transforms);
    assert_eq!(scene.scrolls.get(scroll).unwrap().offset.current(), [0.0, 35.0]);
    assert_eq!(scene.transforms.world_offset(scroll_tx), [0.0, -35.0]);
    assert_eq!(scene.transforms.world_offset(group_tx), [0.0, 0.0]);
    assert!((after.x - before.x).abs() < 0.01);
    assert!((after.y - (before.y - 25.0)).abs() < 0.01);
    let union_dirty = step
        .dirty_rects
        .iter()
        .copied()
        .fold(Rect::ZERO, Rect::union);
    assert!(union_dirty.contains([before.x + 1.0, before.y + 1.0]));
    assert!(union_dirty.contains([after.x + 1.0, after.y + 1.0]));

    let elevation = Tokens::dark().elevation;
    assert!(elevation.shadow_bounds(track, true).width > elevation.shadow_bounds(track, false).width);
}

#[test]
fn slider_group_and_scroll_view_handle_pointer_and_cancel_cleanly() {
    let mut group: SliderGroup<u32, (f32, f32)> = SliderGroup::with_filter(|id| *id < 10);
    assert!(group.accepts(&1));
    assert!(!group.accepts(&10));
    let track = Rect::new(20.0, 20.0, 200.0, 8.0);
    let meta = (0.0_f32, 100.0_f32);
    let mut seq = 1u64;
    let down_ev = PointerEvent::mouse(
        MouseButton::Primary,
        PointerPhase::Down,
        [120.0, 24.0],
        [400.0, 400.0],
        1_000_000,
    );
    let resp = group
        .handle_pointer(
            &down_ev,
            Some(SliderHit { id: &1, track, vertical: false, value: 20.0, meta: &meta }),
            || { let s = seq; seq += 1; s },
            |(lo, hi), _, frac| lo + (hi - lo) * frac,
            |id, phase, v, _| Some((*id, phase, v)),
        )
        .expect("slider down");
    assert_eq!(resp.capture, CaptureAction::Request);
    assert_eq!(resp.intents_vec(), vec![(1, PointerPhase::Down, 50.0)]);
    assert!(group.is_dragging());

    let cancel_ev = down_ev.with_phase(PointerPhase::Cancel);
    let cancel = group
        .handle_pointer(
            &cancel_ev,
            None,
            || 0,
            |_, v, _| v,
            |id, phase, v, _| Some((*id, phase, v)),
        )
        .expect("slider cancel");
    assert_eq!(cancel.capture, CaptureAction::Release);
    assert!(cancel.effects_vec().is_empty());
    assert_eq!(cancel.intents_vec(), vec![(1, PointerPhase::Cancel, 20.0)]);
    assert!(!group.has_active());

    let mut transforms = TransformTree::new();
    let mut scrolls = ScrollTree::new();
    let scroll_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let scroll_id = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 400.0),
        viewport_size: Size::new(200.0, 200.0),
        transform: scroll_tx,
    });
    let binding = crate::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id,
        transform_id: scroll_tx,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        max_scroll_y: 200.0,
        axis: contact_gestures::Axis::Vertical,
    };
    let mut harness = ScrollChainHarness::new(ScrollAreaKey(9), binding, 0.0);
    let (mouse_bg, _) = harness.route(down_ev);
    assert!(!mouse_bg.consumed && !harness.has_capture() && !harness.scroll().has_active_drag());
    assert!(mouse_bg.effects_vec().is_empty());

    let pen_down = |phase| PointerEvent::pen(7, phase, [120.0, 24.0], [400.0, 400.0], 1_000_000);
    let (tap_down, _) = harness.route(pen_down(PointerPhase::Down));
    assert!(tap_down.consumed && harness.has_capture());
    let (tap_up, _) = harness.route(pen_down(PointerPhase::Up));
    assert!(!harness.has_capture() && !harness.scroll().has_active_drag());
    assert!(tap_up.intents_vec().is_empty());

    let _ = harness.route(PointerEvent::pen(7, PointerPhase::Down, [120.0, 120.0], [400.0, 400.0], 2_000_000));
    let (pen_drag, tr) = harness.route(PointerEvent::pen(7, PointerPhase::Move, [120.0, 80.0], [400.0, 400.0], 10_000_000));
    assert!(matches!(tr, CaptureTransition::Started(PointerSource::Pen { .. }, _)));
    assert_eq!(pen_drag.effects_vec(), vec![Effect::ScrollTo(ScrollAreaKey(9), 40.0)]);
    let (_, tr_up) = harness.route(PointerEvent::pen(7, PointerPhase::Up, [120.0, 80.0], [400.0, 400.0], 18_000_000));
    assert!(matches!(tr_up, CaptureTransition::Released(PointerSource::Pen { .. })));
    assert!(!harness.has_capture() && !harness.scroll().has_active_drag());
}

#[derive(Clone, Debug, PartialEq)]
enum ToyHit {
    Button(u32),
    Row { id: u32 },
    ScrollViewport,
}

#[test]
fn owned_hits_push_splice_and_scrolled_queries_route_owners_and_rebase_geometry() {
    let mut hits: OwnedHits<ToyHit, Owner> = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    assert!(hits.is_empty());

    let vp_rect = Rect::new(10.0, 20.0, 120.0, 100.0);
    hits.push(vp_rect, true, None, Owner::PanelA, ToyHit::Button(1));
    hits.push_shaped(
        Rect::new(20.0, 30.0, 40.0, 40.0),
        HitShape::Circle,
        true,
        None,
        Owner::PanelB,
        ToyHit::Button(2),
    );
    assert_eq!(hits.len(), 2);

    let (_, owner, target, _) = hits.hit_test_owned([40.0, 50.0]).expect("circle center");
    assert_eq!(owner, Owner::PanelB);
    assert_eq!(*target, ToyHit::Button(2));

    let (_, corner_owner, corner_target, _) = hits.hit_test_owned([21.0, 31.0]).expect("outside circle hits background");
    assert_eq!(corner_owner, Owner::PanelA);
    assert_eq!(*corner_target, ToyHit::Button(1));

    let mut sub_scrolls = ScrollTree::new();
    let local_scroll = sub_scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(100.0, 240.0),
        viewport_size: Size::new(100.0, 80.0),
        transform: TransformId::ROOT,
    });
    let mut dst_scrolls = ScrollTree::new();
    for _ in 0..3 {
        dst_scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::default(),
            content_size: Size::new(100.0, 100.0),
            viewport_size: Size::new(100.0, 100.0),
            transform: TransformId::ROOT,
        });
    }
    let scroll_offset = dst_scrolls.splice(sub_scrolls.nodes());
    let rebased_scroll = scroll_offset.rebase(local_scroll);

    let entries = vec![
        HitEntry {
            parent: None,
            rect: Rect::new(0.0, 0.0, 100.0, 80.0),
            radii: Radii::ZERO,
            mask: None,
            window_part: None,
            pointer_filter: ctk_scene::HitPointerFilter::All,
            exclusive_touch: false,
            shape: ShapeKind::Squircle,
            cursor: CursorIcon::Default.into(),
            opaque: true,
            scroll_id: Some(local_scroll),
            scroll_viewport: crate::hit::ScrollViewportMark::Fitting,
            targeting: crate::hit::HitTargeting::Any,
            surface: None,
            steer: None,
            target: ToyHit::ScrollViewport,
        },
        HitEntry {
            parent: None,
            rect: Rect::new(5.0, 50.0, 90.0, 20.0),
            radii: Radii::ZERO,
            mask: None,
            window_part: None,
            pointer_filter: ctk_scene::HitPointerFilter::All,
            exclusive_touch: false,
            shape: ShapeKind::Squircle,
            cursor: CursorIcon::Default.into(),
            opaque: true,
            scroll_id: Some(local_scroll),
            scroll_viewport: crate::hit::ScrollViewportMark::None,
            targeting: crate::hit::HitTargeting::Any,
            surface: None,
            steer: None,
            target: ToyHit::Row { id: 9 },
        },
    ];
    hits.splice_entries(&entries, &[Owner::PanelA], |parent| parent, [200.0, 100.0], scroll_offset, |_| Owner::PanelB, |_| None);

    let scroll_offsets = [ScrollHitOffset {
        scroll_id: rebased_scroll,
        viewport_rect: Rect::new(200.0, 100.0, 100.0, 80.0),
        delta_y: -30.0, offset_y: None, axis: contact_gestures::Axis::Vertical, coasting: false,
    }];
    let (_, row_owner, row_target, row_rect) = hits
        .hit_test_owned_scrolled([220.0, 125.0], &scroll_offsets)
        .expect("scrolled row hit");
    assert_eq!(row_owner, Owner::PanelB);
    assert_eq!(row_rect, Rect::new(205.0, 120.0, 90.0, 20.0));
    assert_eq!(*row_target, ToyHit::Row { id: 9 });

    let mut cut_off = scroll_offsets;
    cut_off[0].delta_y = -40.0;
    assert_eq!(hits.rect_of(&cut_off, &ToyHit::Row { id: 9 }), Some(Rect::new(205.0, 110.0, 90.0, 20.0)));
    cut_off[0].delta_y = -60.0;
    assert_eq!(hits.rect_of(&cut_off, &ToyHit::Row { id: 9 }), Some(Rect::new(205.0, 100.0, 90.0, 10.0)));
    assert_eq!(hits.whole_rect_of(&cut_off, &ToyHit::Row { id: 9 }), Some(Rect::new(205.0, 90.0, 90.0, 20.0)));

    let (_, vp_target, vp_hit_rect) = hits
        .hit_test_scrolled([220.0, 155.0], &scroll_offsets)
        .expect("scroll viewport stays unshifted");
    assert_eq!(*vp_target, ToyHit::ScrollViewport);
    assert_eq!(vp_hit_rect, Rect::new(200.0, 100.0, 100.0, 80.0));

    let matched = hits.hit_test_matching([40.0, 50.0], |_rect, owner, target| match target {
        ToyHit::Button(id) => Some((*owner, *id)),
        _ => None,
    });
    assert_eq!(matched, Some((Owner::PanelB, 2)));

    assert_eq!(
        hits.find_rect(|t| matches!(t, ToyHit::Button(1))),
        Some(vp_rect)
    );
    assert_eq!(
        hits.find_map(|t| match t {
            ToyHit::Row { id } => Some(*id),
            _ => None,
        }),
        Some(9)
    );
    assert_eq!(hits.iter().count(), 4);
    assert_eq!(hits.iter_owned().count(), 4);
    assert_eq!(
        hits.iter_entries()
            .find_map(|(_, sid, _, t)| matches!(t, ToyHit::ScrollViewport).then_some(sid)),
        Some(Some(rebased_scroll))
    );

    let clipped = hits.to_hit_test_regions();
    assert_eq!(clipped.0.len(), 4);

    let routed = RoutedHit {
        owner: Owner::PanelA,
        target: ToyHit::Button(7),
    };
    assert_eq!(routed.owner, Owner::PanelA);

    hits.clear();
    assert!(hits.is_empty());
}

#[test]
fn retained_subtree_cache_stamps_owners_and_splices_with_rebased_clips_scrolls_and_transforms() {
    let mut alloc_transforms = TransformTree::new();
    let _unused_tx = alloc_transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let root_tx = alloc_transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let child_tx = alloc_transforms.push(Some(root_tx), [4.0, 6.0], [1.0, 1.0]);
    let base_rect = Rect::new(10.0, 20.0, 120.0, 80.0);
    assert_ne!(rect_bits(base_rect), rect_bits(base_rect.translate(1.0, 0.0)));

    let tokens = Tokens::dark();

    let make_subtree = |rev: u64| -> RetainedSubtree<ToyHit, Owner> {
        let mut builder: SubtreeBuilder<ToyHit, Owner> = SubtreeBuilder::new([800.0, 600.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        builder.push_root_transform(root_tx);
        builder.transforms.push(SubtreeTransform {
            id: child_tx,
            parent: Some(root_tx),
            translation: [4.0, 6.0],
            scale: [1.0, 1.0],
        });
        let scroll0 = builder.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::default(),
            content_size: Size::new(120.0, 300.0),
            viewport_size: Size::new(120.0, 80.0),
            transform: child_tx,
        });
        {
            let mut ctx = crate::PaintCtx::from_builder(&mut builder);
            ctx.transform = root_tx;
            ctx.glass_surface(
                base_rect,
                Radii::uniform(8.0),
                ShapeKind::Squircle,
                crate::GlassSurfaceStyle {
                    tint: ctk_scene::Color([0.2, 0.2, 0.2, 0.8]),
                    border: crate::Border::new(ctk_scene::Color([1.0, 1.0, 1.0, 0.1]), 1.0),
                    shadow: tokens.shadow(false),
                    radius: 8.0,
                    contrast: None,
                },
                GlassMode::CanvasBlur,
            );
            let clip0 = ctx.push_clip(None, base_rect, Radii::ZERO, root_tx);
            let clip1 = ctx.push_clip(Some(clip0), Rect::new(14.0, 24.0, 100.0, 60.0), Radii::ZERO, child_tx);
            ctx.transform = child_tx;
            ctx.clip = Some(clip1);
            ctx.declare(Rect::new(15.0, 25.0, 40.0, 20.0))
                .radii(Radii::uniform(4.0))
                .fill(ctk_scene::Color([1.0, 0.0, 0.0, 1.0]))
                .finish();
            ctx.clip = Some(clip0);
            ctx.declare(Rect::new(60.0, 25.0, 16.0, 16.0))
                .icon("star", ctk_scene::Color::WHITE, None)
                .finish();
            ctx.clip = Some(clip1);
            ctx.declare(Rect::new(15.0, 50.0, 80.0, 16.0))
                .text("demo", crate::TypeStyle { size: 12.0, line_height: 16.0, weight: 400.0 }, ctk_scene::Color::WHITE, TextAlign::Start)
                .max_lines(Some(1))
                .finish();
        }
        builder.hits.push(
            Rect::new(15.0, 25.0, 40.0, 20.0),
            true,
            None,
            ToyHit::Button(1),
        );
        builder.stamp_hit_owners(|_| Owner::PanelA);
        builder.hits.push(
            Rect::new(15.0, 50.0, 80.0, 20.0),
            true,
            Some(scroll0),
            ToyHit::Row { id: 5 },
        );
        builder.finish(rev, Some(root_tx), base_rect, false, |_| Owner::PanelB)
    };

    let subtree = make_subtree(1);

    let mut transforms = TransformTree::new();
    let mut clips = ClipTree::new();
    let _pre_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 800.0, 600.0),
        radii: Radii::ZERO,
        shape: ctk_scene::ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    let mut scrolls = ScrollTree::new();
    let _pre_scroll = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(100.0, 200.0),
        viewport_size: Size::new(100.0, 100.0),
        transform: TransformId::ROOT,
    });
    let mut list = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let mut hits: OwnedHits<ToyHit, Owner> = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);

    let mut target = SubtreeSpliceTarget {
        transforms: &mut transforms,
        clips: &mut clips,
        effects: &mut ctk_scene::EffectTree::new(),
        damage: &mut Vec::new(),
        scrolls: &mut scrolls,
        list: &mut list,
        hits: &mut hits,
        hit_transforms: &mut Vec::new(),
        declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
    };
    let offsets = subtree.splice_into([100.0, 50.0], false, true, &mut target, |_| Owner::PanelB);
    assert!(!offsets.clip.is_zero());
    assert!(!offsets.scroll.is_zero());

    assert_eq!(transforms.get(root_tx).unwrap().translation, [100.0, 50.0]);
    assert_eq!(transforms.get(child_tx).unwrap().translation, [4.0, 6.0]);
    let clip_ids: Vec<ClipId> = clips.ids().collect();
    assert_eq!(clip_ids.len(), 3);
    assert_eq!(clips.get(clip_ids[2]).unwrap().parent, Some(clip_ids[1]));
    assert_eq!(scrolls.len(), 2);

    let rebased_clips: Vec<Option<ClipId>> = list
        .commands
        .iter()
        .map(|cmd| match cmd {
            DrawCmd::QuadSdf { clip, .. }
            | DrawCmd::ShadowSdf { clip, .. }
            | DrawCmd::GlassPanel { clip, .. }
            | DrawCmd::Icon { clip, .. } => *clip,
            DrawCmd::TextRun(run) => run.clip,
            _ => None,
        })
        .collect();
    assert_eq!(
        rebased_clips,
        vec![None, None, Some(clip_ids[2]), Some(clip_ids[1]), Some(clip_ids[2])]
    );

    let (_, btn_owner, btn_target, btn_rect) = hits
        .hit_test_owned([125.0, 80.0])
        .expect("translated button hit");
    assert_eq!(btn_owner, Owner::PanelA);
    assert_eq!(*btn_target, ToyHit::Button(1));
    assert_eq!(btn_rect, Rect::new(115.0, 75.0, 40.0, 20.0));

    let rebased_scroll = offsets.scroll.rebase(
        subtree.hits[1].scroll_id.expect("subtree scroll id"),
    );
    let scroll_offsets = [ScrollHitOffset {
        scroll_id: rebased_scroll,
        viewport_rect: Rect::new(100.0, 50.0, 160.0, 120.0),
        delta_y: -15.0, offset_y: None, axis: contact_gestures::Axis::Vertical, coasting: false,
    }];
    let (_, row_owner, row_target, row_rect) = hits
        .hit_test_owned_scrolled([130.0, 90.0], &scroll_offsets)
        .expect("rebased scroll hit");
    assert_eq!(row_owner, Owner::PanelB);
    assert_eq!(row_rect, Rect::new(115.0, 85.0, 80.0, 20.0));
    assert_eq!(*row_target, ToyHit::Row { id: 5 });
}

#[test]
fn a11y_tree_builder_assembles_parents_focus_and_keyed_owners() {
    let (root_id, container_id, fallback_id) = (accesskit::NodeId(1), accesskit::NodeId(2), accesskit::NodeId(3));
    let (id0, id1, id2) = (accesskit::NodeId(10), accesskit::NodeId(20), accesskit::NodeId(30));

    let bounds = Rect::new(10.0, 20.0, 100.0, 30.0);
    let mut builder = crate::TreeBuilder::new(root_id, fallback_id)
        .with_toolkit("ToyApp", "1.0")
        .with_requested_focus(Some(id0));
    let mut container = accesskit::Node::new(accesskit::Role::Group);
    container.set_children(vec![fallback_id]);
    builder.push_node(fallback_id, accesskit::Node::new(accesskit::Role::Pane));
    builder.push_child(root_id, container_id, container);
    builder.emit_keyed("first", |tree| {
        tree.push_child(container_id, id0, crate::a11y::labeled_button("first", "first", bounds));
        tree.request_focus(crate::FocusPriority::SEARCH, id0);
    });
    builder.emit_keyed("second", |tree| {
        tree.push_child(container_id, id1, crate::a11y::labeled_button("second", "second", bounds));
        tree.request_focus(crate::FocusPriority::MODAL, id1);
    });
    builder.emit_keyed("third", |tree| {
        tree.push_child(root_id, id2, crate::a11y::labeled_button("third", "third", bounds));
        tree.request_focus(crate::FocusPriority::MODAL, id2);
    });
    assert!(!builder.push_node(id0, accesskit::Node::new(accesskit::Role::Button)));
    assert_eq!(builder.node(id0).and_then(|n| n.label()), Some("first"));

    let built = builder.finish(accesskit::Node::new(accesskit::Role::Window));
    assert_eq!(built.update.focus, id2);
    assert_eq!(
        (
            built.owners.owner_of(id0),
            built.owners.owner_of(id1),
            built.owners.owner_of(id2),
            built.owners.owner_of(root_id),
        ),
        (Some("first"), Some("second"), Some("third"), None)
    );
    let nodes: std::collections::HashMap<_, _> = built.update.nodes.into_iter().collect();
    assert_eq!(nodes[&root_id].children(), &[container_id, id2]);
    assert_eq!(nodes[&container_id].children(), &[fallback_id, id0, id1]);

    let mut b_present = crate::TreeBuilder::<usize>::new(root_id, fallback_id).with_requested_focus(Some(id0));
    b_present.push_child(root_id, id0, accesskit::Node::new(accesskit::Role::Button));
    assert_eq!(b_present.finish(accesskit::Node::new(accesskit::Role::Window)).update.focus, id0);

    let mut b_missing = crate::TreeBuilder::<usize>::new(root_id, fallback_id).with_requested_focus(Some(accesskit::NodeId(99)));
    b_missing.push_child(root_id, fallback_id, accesskit::Node::new(accesskit::Role::Pane));
    assert_eq!(b_missing.finish(accesskit::Node::new(accesskit::Role::Window)).update.focus, fallback_id);
}

#[test]
fn deferred_a11y_nodes_land_where_their_owner_places_them() {
    let (root, group, grip, a_content, b_slider, b_content) =
        (accesskit::NodeId(1), accesskit::NodeId(2), accesskit::NodeId(3), accesskit::NodeId(4), accesskit::NodeId(5), accesskit::NodeId(6));
    let node = || accesskit::Node::new(accesskit::Role::Button);
    let mut tree = crate::TreeBuilder::<&str>::new(root, root);
    tree.defer("a", Some(group), a_content, node());
    tree.defer("b", Some(group), b_content, node());
    tree.push_child(root, group, accesskit::Node::new(accesskit::Role::Group));
    tree.push_child(group, grip, node());
    tree.emit_deferred(&"a");
    tree.emit_keyed("b", |t| {
        t.push_child(group, b_slider, node());
    });
    let built = tree.finish(accesskit::Node::new(accesskit::Role::Window));
    assert_eq!((built.owners.owner_of(a_content), built.owners.owner_of(b_content)), (Some("a"), Some("b")));
    let nodes: std::collections::HashMap<_, _> = built.update.nodes.into_iter().collect();
    assert_eq!(nodes[&group].children(), &[grip, a_content, b_slider, b_content]);
}

#[test]
fn placement_places_flips_aligns_and_clamps_within_viewport() {
    let vp = Rect::new(0.0, 0.0, 1600.0, 1000.0);
    let below = crate::place_anchored(crate::PlacementRequest::new(
        Rect::new(100.0, 40.0, 80.0, 28.0),
        Size::new(200.0, 150.0),
        vp,
    ));
    assert_eq!(below.side, crate::PlacementSide::Bottom);
    assert!(!below.flipped);
    assert_eq!(below.rect, Rect::new(100.0, 68.0, 200.0, 150.0));

    let flipped_up = crate::place_anchored(crate::PlacementRequest::new(
        Rect::new(1500.0, 920.0, 80.0, 28.0),
        Size::new(200.0, 150.0),
        vp,
    ));
    assert_eq!(flipped_up.side, crate::PlacementSide::Top);
    assert!(flipped_up.flipped);
    assert_eq!(flipped_up.rect, Rect::new(1400.0, 770.0, 200.0, 150.0));

    let flipped_left = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(1450.0, 200.0, 40.0, 60.0),
            Size::new(200.0, 100.0),
            vp,
        )
        .with_side(crate::PlacementSide::Right)
        .with_align(crate::PlacementAlign::Center)
        .with_gap(8.0),
    );
    assert_eq!(flipped_left.side, crate::PlacementSide::Left);
    assert!(flipped_left.flipped);
    assert_eq!(flipped_left.rect, Rect::new(1242.0, 180.0, 200.0, 100.0));

    let clamped_no_flip = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(50.0, 50.0, 40.0, 40.0),
            Size::new(120.0, 200.0),
            Rect::new(0.0, 0.0, 220.0, 180.0),
        )
        .with_align(crate::PlacementAlign::End),
    );
    assert_eq!(clamped_no_flip.side, crate::PlacementSide::Bottom);
    assert!(!clamped_no_flip.flipped);
    assert_eq!(clamped_no_flip.rect, Rect::new(0.0, 0.0, 120.0, 200.0));

    let unclamped = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(1550.0, 40.0, 40.0, 20.0),
            Size::new(200.0, 100.0),
            vp,
        )
        .with_flip(false)
        .with_clamp(false),
    );
    assert_eq!(unclamped.rect, Rect::new(1550.0, 60.0, 200.0, 100.0));

    let theme = crate::DefaultTheme::dark();
    let tip_style = crate::TooltipCatalog::tooltip_style(&theme, crate::DefaultClass, crate::SurfaceTone::Opaque);
    let popup: crate::PopupModel<&str, ()> = crate::PopupModel::tooltip(
        1,
        "Item Tip".into(),
        Rect::new(1580.0, 985.0, 0.0, 0.0),
        &tip_style,
        0,
    );
    assert_eq!(popup.anchor_rect, Rect::new(1580.0, 985.0, 1.0, 1.0));
    let placed = popup.placement(vp);
    assert_eq!(placed.side, crate::PlacementSide::Top);
    assert!(placed.flipped);
    assert!(placed.rect.max_x() <= vp.max_x() && placed.rect.y >= 0.0);
    assert_eq!(popup.placed_rect(vp), placed.rect);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ToyKey {
    Button,
    Slider,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ToyTarget {
    ButtonHit(u32),
    SliderHit,
}

#[derive(Clone, Debug, PartialEq)]
enum ToyMsg {
    Pressed(u32),
    Dragged(f32),
    A11yClicked(ToyKey),
}

struct ToyCtx<'a> {
    button_radius: u64,
    slider_radius: u64,
    button_offset: [f32; 2],
    slider: crate::Presence,
    root_a11y: accesskit::NodeId,
    label: &'a str,
    routed_events: usize,
}

struct ToyButton {
    rect: Rect,
    tx: TransformId,
    node_id: accesskit::NodeId,
    builds: usize,
    pointer_calls: usize,
    a11y_calls: usize,
}

struct ToySlider {
    rect: Rect,
    node_id: accesskit::NodeId,
    dragging: bool,
    builds: usize,
    pointer_calls: usize,
    a11y_calls: usize,
}

enum ToyComponent {
    Button(ToyButton),
    Slider(ToySlider),
}

impl crate::Component for ToyComponent {
    type Key = ToyKey;
    type BuildCtx<'a> = ToyCtx<'a>;
    type EventCtx<'a> = ToyCtx<'a>;
    type Target = ToyTarget;
    type Msg = ToyMsg;

    fn key(&self) -> ToyKey {
        match self {
            Self::Button(_) => ToyKey::Button,
            Self::Slider(_) => ToyKey::Slider,
        }
    }

    fn presence(&self, ctx: &ToyCtx<'_>) -> crate::Presence {
        match self {
            Self::Button(_) => crate::Presence::Live,
            Self::Slider(_) => ctx.slider,
        }
    }

    fn translation(&self, ctx: &ToyCtx<'_>) -> [f32; 2] {
        match self {
            Self::Button(_) => ctx.button_offset,
            Self::Slider(_) => [0.0, 0.0],
        }
    }


    fn build(
        &mut self,
        inputs: &mut crate::BuildInputs<'_, '_, Self>,
        out: &mut crate::PaintCtx<'_, ToyTarget, ToyKey>,
    ) {
        match self {
            Self::Button(btn) => {
                btn.builds += 1;
                let radius = inputs.read(|ctx| ctx.button_radius) as f32;
                out.set_root_transform(btn.tx);
                out.set_base_rect(btn.rect, false);
                out.with_transform(btn.tx, |out| {
                    out.declare(btn.rect)
                        .radii(Radii::uniform(radius))
                        .fill(ctk_scene::Color([0.2, 0.4, 0.8, 1.0]))
                        .hit(ToyTarget::ButtonHit(7))
                        .finish();
                });
            }
            Self::Slider(sl) => {
                sl.builds += 1;
                let radius = inputs.read(|ctx| ctx.slider_radius) as f32;
                out.set_base_rect(sl.rect, false);
                out.declare(sl.rect)
                    .radii(Radii::uniform(radius))
                    .fill(ctk_scene::Color([0.8, 0.3, 0.2, 1.0]))
                    .hit(ToyTarget::SliderHit)
                    .finish();
            }
        }
    }

    fn accessibility(&self, ctx: &ToyCtx<'_>, tree: &mut crate::TreeBuilder<ToyKey>) {
        match self {
            Self::Button(btn) => {
                let node = crate::a11y::labeled_button(
                    "toy-btn",
                    ctx.label,
                    btn.rect.translate(ctx.button_offset[0], ctx.button_offset[1]),
                );
                tree.push_child(ctx.root_a11y, btn.node_id, node);
            }
            Self::Slider(sl) => {
                let mut node = accesskit::Node::new(accesskit::Role::Slider);
                node.set_label("toy-slider");
                node.set_bounds(crate::a11y::ak_rect(sl.rect));
                node.add_action(accesskit::Action::Click);
                tree.push_child(ctx.root_a11y, sl.node_id, node);
            }
        }
    }

    fn handle(
        &mut self,
        ctx: &mut ToyCtx<'_>,
        hit: Option<&crate::RoutedHit<ToyTarget, ToyKey>>,
        _hit_rect: Rect,
        input: crate::ComponentInput<'_, Self::Target, Self::Key>,
    ) -> Update<ToyMsg> {
        let crate::ComponentInput::Pointer(ev, _) = input else {
            return Update::ignored();
        };
        ctx.routed_events += 1;
        match self {
            Self::Button(btn) => {
                btn.pointer_calls += 1;
                if ev.phase == PointerPhase::Down
                    && let Some(crate::RoutedHit {
                        target: ToyTarget::ButtonHit(id),
                        ..
                    }) = hit
                {
                    Update::intent(ToyMsg::Pressed(*id))
                } else {
                    Update::ignored()
                }
            }
            Self::Slider(sl) => {
                sl.pointer_calls += 1;
                match ev.phase {
                    PointerPhase::Down => {
                        sl.dragging = true;
                        Update::intent(ToyMsg::Dragged(ev.pos[0])).with_capture()
                    }
                    PointerPhase::Move if sl.dragging => {
                        Update::intent(ToyMsg::Dragged(ev.pos[0]))
                    }
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave if sl.dragging => {
                        sl.dragging = false;
                        Update::consumed().with_release()
                    }
                    _ => Update::ignored(),
                }
            }
        }
    }

    fn accessibility_action(
        &mut self,
        ctx: &mut ToyCtx<'_>,
        req: &accesskit::ActionRequest,
    ) -> Option<Update<ToyMsg>> {
        ctx.routed_events += 1;
        match self {
            Self::Button(btn) => {
                btn.a11y_calls += 1;
                (req.target_node == btn.node_id && req.action == accesskit::Action::Click)
                    .then(|| Update::intent(ToyMsg::A11yClicked(ToyKey::Button)))
            }
            Self::Slider(sl) => {
                sl.a11y_calls += 1;
                (req.target_node == sl.node_id && req.action == accesskit::Action::Click)
                    .then(|| Update::intent(ToyMsg::A11yClicked(ToyKey::Slider)))
            }
        }
    }
}

fn splice_toy_scene(
    host: &mut crate::Components<ToyComponent>,
    ctx: &ToyCtx<'_>,
) -> (TransformTree, DisplayList, crate::OwnedHits<ToyTarget, ToyKey>) {
    let mut transforms = TransformTree::new();
    let mut clips = ClipTree::new();
    let mut scrolls = ScrollTree::new();
    let mut list = DisplayList::new(Size::new(400.0, 300.0), 1.0);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    let mut target = crate::SubtreeSpliceTarget {
        transforms: &mut transforms,
        clips: &mut clips,
        effects: &mut ctk_scene::EffectTree::new(),
        damage: &mut Vec::new(),
        scrolls: &mut scrolls,
        list: &mut list,
        hits: &mut hits,
        hit_transforms: &mut Vec::new(),
        declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
    };
    host.build_scene(ctx, [400.0, 300.0], 1.0, &mut target);
    (transforms, list, hits)
}

#[test]
fn keyed_components_host_caches_routes_hits_and_assembles_a11y() {
    let root_id = accesskit::NodeId(1);
    let btn_node = accesskit::NodeId(10);
    let slider_node = accesskit::NodeId(20);
    let mut alloc_tx = TransformTree::new();
    let btn_tx = alloc_tx.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);

    let mut host = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    host.push(ToyComponent::Button(ToyButton {
        rect: Rect::new(10.0, 10.0, 80.0, 30.0),
        tx: btn_tx,
        node_id: btn_node,
        builds: 0,
        pointer_calls: 0,
        a11y_calls: 0,
    }));
    host.push(ToyComponent::Slider(ToySlider {
        rect: Rect::new(10.0, 60.0, 120.0, 24.0),
        node_id: slider_node,
        dragging: false,
        builds: 0,
        pointer_calls: 0,
        a11y_calls: 0,
    }));

    let mut ctx = ToyCtx {
        button_radius: 1,
        slider_radius: 1,
        button_offset: [0.0, 0.0],
        slider: crate::Presence::Live,
        root_a11y: root_id,
        label: "Apply",
        routed_events: 0,
    };

    let (_, list0, _) = splice_toy_scene(&mut host, &ctx);
    assert_eq!(list0.commands.len(), 2);
    let btn_rev0 = host.revision(&ToyKey::Button).unwrap();
    let sl_rev0 = host.revision(&ToyKey::Slider).unwrap();

    ctx.button_offset = [50.0, 20.0];
    let (mut transforms1, list1, hits1) = splice_toy_scene(&mut host, &ctx);
    transforms1.resolve();
    assert!(!transforms1.is_moving(btn_tx), "a component placed without a contact is at rest");
    assert_eq!(list1.commands.len(), 2);
    assert_eq!(host.revision(&ToyKey::Button), Some(btn_rev0));
    assert_eq!(host.revision(&ToyKey::Slider), Some(sl_rev0));
    assert_eq!(transforms1.get(btn_tx).unwrap().translation, [50.0, 20.0]);

    ctx.slider_radius = 2;
    let (_, _, hits2) = splice_toy_scene(&mut host, &ctx);
    assert_eq!(host.revision(&ToyKey::Button), Some(btn_rev0));
    assert_eq!(host.revision(&ToyKey::Slider), Some(sl_rev0 + 1));

    let builds = |h: &crate::Components<ToyComponent>| {
        let b = match h.get(&ToyKey::Button).unwrap() {
            ToyComponent::Button(x) => x.builds,
            _ => unreachable!(),
        };
        let s = match h.get(&ToyKey::Slider).unwrap() {
            ToyComponent::Slider(x) => x.builds,
            _ => unreachable!(),
        };
        (b, s)
    };
    assert_eq!(builds(&host), (1, 2));

    let (_, owner_b, _, _) = hits1.hit_test_owned([70.0, 40.0]).expect("translated button hit");
    assert_eq!(owner_b, ToyKey::Button);
    let (_, owner_s, _, _) = hits2.hit_test_owned([40.0, 70.0]).expect("slider hit");
    assert_eq!(owner_s, ToyKey::Slider);

    let click_btn = host.route_pointer(
        &mut ctx,
        &hits2,
        PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [70.0, 40.0], [400.0, 300.0], 1),
    );
    assert_eq!(click_btn.intents_vec(), vec![ToyMsg::Pressed(7)]);

    let miss = host.route_pointer(
        &mut ctx,
        &hits2,
        PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [350.0, 250.0], [400.0, 300.0], 2),
    );
    assert!(!miss.consumed);

    let down_sl = host.route_pointer(
        &mut ctx,
        &hits2,
        PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 70.0], [400.0, 300.0], 3),
    );
    assert_eq!(down_sl.intents_vec(), vec![ToyMsg::Dragged(40.0)]);
    assert_eq!(host.captured_owner(), Some(ToyKey::Slider));

    let move_sl = host.route_pointer(
        &mut ctx,
        &hits2,
        PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [95.0, 70.0], [400.0, 300.0], 4),
    );
    assert_eq!(move_sl.intents_vec(), vec![ToyMsg::Dragged(95.0)]);
    let dragged_moving = |host: &mut crate::Components<ToyComponent>, ctx: &ToyCtx<'_>| {
        let (mut transforms, _, _) = splice_toy_scene(host, ctx);
        transforms.resolve();
        transforms.is_moving(btn_tx)
    };
    assert!(!dragged_moving(&mut host, &ctx), "a held contact alone does not unsnap components it does not move");
    ctx.button_offset = [62.5, 20.0];
    assert!(dragged_moving(&mut host, &ctx), "a component displaced during a contact drag keeps subpixel motion");

    let up_sl = host.route_pointer(
        &mut ctx,
        &hits2,
        PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [95.0, 70.0], [400.0, 300.0], 5),
    );
    assert!(up_sl.consumed);
    assert!(!host.has_capture());
    assert!(!dragged_moving(&mut host, &ctx), "releasing the contact lands the component on the pixel grid");

    let tree0 = host.build_accessibility(
        &ctx,
        crate::TreeBuilder::new(root_id, btn_node),
        accesskit::Node::new(accesskit::Role::Window),
    );
    let nodes0: std::collections::HashMap<_, _> = tree0.nodes.into_iter().collect();
    assert_eq!(nodes0[&root_id].children(), &[btn_node, slider_node]);
    assert_eq!(host.a11y_owner_of(btn_node), Some(ToyKey::Button));
    assert_eq!(host.a11y_owner_of(slider_node), Some(ToyKey::Slider));

    let req_slider = accesskit::ActionRequest {
        action: accesskit::Action::Click,
        target_tree: accesskit::TreeId::ROOT,
        target_node: slider_node,
        data: None,
    };
    let a11y_sl = host
        .route_accessibility_action(&mut ctx, &req_slider)
        .expect("slider a11y handled");
    assert_eq!(a11y_sl.intents_vec(), vec![ToyMsg::A11yClicked(ToyKey::Slider)]);
    let a11y_counts = |h: &crate::Components<ToyComponent>| {
        let b = match h.get(&ToyKey::Button).unwrap() {
            ToyComponent::Button(x) => x.a11y_calls,
            _ => unreachable!(),
        };
        let s = match h.get(&ToyKey::Slider).unwrap() {
            ToyComponent::Slider(x) => x.a11y_calls,
            _ => unreachable!(),
        };
        (b, s)
    };
    assert_eq!(a11y_counts(&host), (0, 1));

    let req_btn = accesskit::ActionRequest {
        target_node: btn_node,
        ..req_slider
    };
    let a11y_btn = host
        .route_accessibility_action(&mut ctx, &req_btn)
        .expect("button a11y handled");
    assert_eq!(a11y_btn.intents_vec(), vec![ToyMsg::A11yClicked(ToyKey::Button)]);
    assert_eq!(a11y_counts(&host), (1, 1));
    assert_eq!(ctx.routed_events, 6);

    host.sync_order(&[ToyKey::Slider, ToyKey::Button], |_| unreachable!());
    assert_eq!(host.revision(&ToyKey::Button), Some(btn_rev0));
    assert_eq!(host.revision(&ToyKey::Slider), Some(sl_rev0 + 1));

    let tree1 = host.build_accessibility(
        &ctx,
        crate::TreeBuilder::new(root_id, btn_node),
        accesskit::Node::new(accesskit::Role::Window),
    );
    let nodes1: std::collections::HashMap<_, _> = tree1.nodes.into_iter().collect();
    assert_eq!(nodes1[&root_id].children(), &[slider_node, btn_node]);

    let slider_at = [40.0, 70.0];
    host.route_hover(Some((ToyKey::Slider, ToyTarget::SliderHit)));
    ctx.slider = crate::Presence::Inert;
    let (_, list_inert, hits_inert) = splice_toy_scene(&mut host, &ctx);
    assert_eq!(list_inert.commands.len(), 2, "an inert component still paints");
    assert!(hits_inert.hit_test_owned(slider_at).is_none(), "but publishes no input from the subtree it built while live");
    assert!(host.hovered().is_none(), "and drops the hover it had before building");
    let a11y = |host: &crate::Components<ToyComponent>, ctx: &ToyCtx<'_>| host.build_accessibility(ctx, crate::TreeBuilder::new(root_id, btn_node), accesskit::Node::new(accesskit::Role::Window))
        .nodes.into_iter().any(|(id, _)| id == slider_node);
    assert!(!a11y(&host, &ctx), "nor offers itself to assistive technology");
    assert_eq!(builds(&host), (1, 2), "the same build serves both");
    ctx.slider = crate::Presence::Live;
    let (_, _, hits_live) = splice_toy_scene(&mut host, &ctx);
    assert_eq!(hits_live.hit_test_owned(slider_at).map(|(_, owner, ..)| owner), Some(ToyKey::Slider));
    assert!(a11y(&host, &ctx));
    assert_eq!(builds(&host), (1, 2));

    ctx.slider = crate::Presence::Hidden;
    let (_, list_hidden, _) = splice_toy_scene(&mut host, &ctx);
    assert_eq!(list_hidden.commands.len(), 1);
    assert_eq!(builds(&host), (1, 2));
}

#[test]
fn a_content_block_keeps_presses_off_the_content_and_leaves_them_to_hits_beneath_even_from_an_inert_subtree() {
    let vp = [200.0, 100.0];
    let mut builder = crate::retained::SubtreeBuilder::<u8, u8>::new(vp, 1.0, false, crate::interaction::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    {
        let mut ctx = crate::paint::PaintCtx::from_builder(&mut builder);
        ctx.hit(Rect::new(0.0, 0.0, 100.0, 100.0), 1);
        ctx.with_interactive(false, |ctx| ctx.block_content(Rect::new(50.0, 0.0, 100.0, 100.0), 2));
        ctx.hit(Rect::new(120.0, 0.0, 30.0, 30.0), 3);
    }
    let subtree = builder.finish_owned(0, 9);
    let points = [[25.0, 50.0], [75.0, 50.0], [130.0, 10.0], [140.0, 50.0], [175.0, 50.0]];
    for (takes_input, routed, opaque) in [
        (true, [Some(1), Some(1), Some(3), None, None], [true, true, true, true, false]),
        (false, [None; 5], [false, true, true, true, false]),
    ] {
        let mut assembly = crate::SceneAssembly::<u8, u8>::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        subtree.splice_into([0.0, 0.0], false, takes_input, &mut assembly.splice_target(), |_| 9);
        let route = |p| assembly.hits.hit_test_owned(p).map(|(_, _, target, _)| *target);
        assert_eq!(points.map(route), routed, "takes_input={takes_input}: a content block leaves presses to the hits beneath it");
        assert!(assembly.hits.iter().all(|(_, target)| *target != 2), "takes_input={takes_input}: a content block is no target");
        let (scene, _) = assembly.finalize(vp, 0, true, 0, &mut crate::PodDamageTracker::default(), &mut crate::CompositorMotionState::default());
        assert_eq!(points.map(|p| scene.hit_regions.opaque_at(p)), opaque, "takes_input={takes_input}: a content block keeps presses off the content");
    }
}

#[test]
fn slider_and_control_widgets_paint_expected_commands_and_layouts() {
    use crate::{
        AxisSlider, CompactSlider, DefaultClass, DefaultSliderClass, DefaultTheme, GripDots,
        Interaction, LabeledSlider, MenuButton, MenuButtonCatalog, PaintCtx, Separator,
        SliderCatalog, SubtreeBuilder, SurfaceTone, ToggleSwitch,
    };

    let theme = DefaultTheme::dark();
    let colors = theme.tokens.color;
    let slider_style = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::NONE);
    let menu_style = theme.menu_button_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let thumb_tx = transforms.push(Some(tx), [0.0, 0.0], [1.0, 1.0]);
    let mut effects = EffectTree::new();
    let effect = effects.push(Some(EffectId::ROOT), 0.9);
    let paint_in = |f: &dyn Fn(&mut PaintCtx<'_, (), ()>)| {
        let mut out: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([400.0, 300.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let root_clip = out.clips.push(ClipNode {
            parent: None,
            rect: Rect::new(0.0, 0.0, 400.0, 300.0),
            radii: Radii::ZERO,
            shape: ctk_scene::ShapeKind::Squircle,
            transform: tx,
        });
        {
            let mut ctx = PaintCtx::from_builder(&mut out);
            ctx.transform = tx;
            ctx.clip = Some(root_clip);
            ctx.effect = effect;
            f(&mut ctx);
        }
        (out.list, out.clips, root_clip)
    };

    let labeled_rect = Rect::new(10.0, 20.0, 200.0, 36.0);
    let labeled = LabeledSlider {
        class: DefaultSliderClass::Labeled,
        label: "Opacity",
        readout: "50%",
        fill: 0.5,
        rect: labeled_rect,
        thumb_transform: thumb_tx,
        state: Interaction::NONE,
    };
    let labeled_style = theme.slider_style(DefaultSliderClass::Labeled, SurfaceTone::Opaque, Interaction::NONE);
    let labeled_layout = LabeledSlider::<DefaultSliderClass>::layout(labeled_rect, &labeled_style);
    let (list, _, clip_id) = paint_in(&|ctx| {
        labeled.paint(ctx, &theme);
    });
    assert!(labeled_layout.label_rect.max_x() < labeled_layout.readout_rect.x);
    assert!(labeled_layout.track_rect.y > labeled_layout.label_rect.y);
    assert_eq!(list.commands.len(), 5);
    assert!(matches!(
        &list.commands[0],
        DrawCmd::TextRun(run) if run.text.as_ref() == "Opacity" && run.transform == tx && run.clip == Some(clip_id) && run.effect == effect
    ));
    assert!(matches!(
        &list.commands[1],
        DrawCmd::TextRun(run) if run.text.as_ref() == "50%" && run.align == TextAlign::End
    ));
    assert!(matches!(
        &list.commands[4],
        DrawCmd::QuadSdf { shape: ShapeKind::Circle, transform, clip: c, effect: e, .. }
            if *transform == thumb_tx && *c == Some(clip_id) && *e == effect
    ));
    let labeled_zero = LabeledSlider {
        fill: 0.0,
        readout: "0%",
        state: Interaction::DISABLED,
        ..labeled
    };
    assert_eq!(paint_in(&|ctx| { labeled_zero.paint(ctx, &theme); }).0.commands.len(), 4);

    let compact = CompactSlider {
        class: DefaultSliderClass::Compact,
        readout: "60%",
        fill: 0.6,
        rect: Rect::new(10.0, 70.0, 90.0, 24.0),
        thumb_transform: thumb_tx,
        state: Interaction::NONE,
    };
    let (compact_list, compact_clips, parent_clip) = paint_in(&|ctx| {
        compact.paint(ctx, &theme);
    });
    let clip_ids: Vec<ClipId> = compact_clips.ids().collect();
    assert_eq!(clip_ids.len(), 2);
    let fill_clip = clip_ids[1];
    assert_eq!(compact_clips.get(fill_clip).unwrap().parent, Some(parent_clip));
    assert_eq!(compact_list.commands.len(), 3);
    assert_eq!(CompactSlider::<DefaultSliderClass>::text_rect(compact.rect, &slider_style).height, slider_style.readout_text.line_height);
    assert!(matches!(
        &compact_list.commands[1],
        DrawCmd::QuadSdf { transform, clip: Some(c), .. } if *transform == thumb_tx && *c == fill_clip
    ));
    assert!(matches!(
        &compact_list.commands[2],
        DrawCmd::TextRun(run) if run.text.as_ref() == "60%" && run.color == colors.text.0
    ));
    let compact_disabled = CompactSlider { fill: 0.0, state: Interaction::DISABLED, ..compact };
    let (disabled, _, _) = paint_in(&|ctx| { compact_disabled.paint(ctx, &theme); });
    assert_eq!(disabled.commands.len(), 2);
    assert!(matches!(&disabled.commands[1], DrawCmd::TextRun(run) if run.color == colors.secondary_text.0));

    let axis_v = AxisSlider {
        class: DefaultSliderClass::AxisVertical,
        readout: "48px",
        fill: 0.75,
        vertical: true,
        rect: Rect::new(10.0, 10.0, 44.0, 140.0),
        radius: 10.0,
        thumb_transform: thumb_tx,
        state: Interaction::NONE,
    };
    let axis_v_style = theme.slider_style(DefaultSliderClass::AxisVertical, SurfaceTone::Opaque, Interaction::NONE);
    let vert_track = AxisSlider::<DefaultSliderClass>::layout_track(axis_v.rect, true, &axis_v_style);
    let (list, _, _) = paint_in(&|ctx| { axis_v.paint(ctx, &theme); });
    assert!(vert_track.height > vert_track.width);
    assert_eq!(list.commands.len(), 5);
    assert!(matches!(
        &list.commands[4],
        DrawCmd::QuadSdf { shape: ShapeKind::Circle, transform, .. } if *transform == thumb_tx
    ));
    let axis_h = AxisSlider {
        class: DefaultSliderClass::AxisHorizontal,
        vertical: false,
        fill: 0.25,
        rect: Rect::new(10.0, 10.0, 180.0, 36.0),
        ..axis_v
    };
    let horiz_track = AxisSlider::<DefaultSliderClass>::layout_track(axis_h.rect, false, &axis_v_style);
    assert!(horiz_track.width > horiz_track.height);
    assert_eq!(paint_in(&|ctx| { axis_h.paint(ctx, &theme); }).0.commands.len(), 5);

    let sep_rect = Rect::new(12.0, 90.0, 160.0, 1.0);
    let (list, _, clip_id) = paint_in(&|ctx| {
        Separator { class: DefaultClass, rect: sep_rect }.paint(ctx, &theme);
    });
    assert_eq!(list.commands.len(), 1);
    assert!(matches!(
        &list.commands[0],
        DrawCmd::QuadSdf { rect, radii, fill, transform, clip: c, effect: e, .. }
            if *rect == sep_rect && *radii == Radii::ZERO && *fill == colors.border.0 && *transform == tx && *c == Some(clip_id) && *e == effect
    ));

    let menu_rect = Rect::new(10.0, 110.0, 180.0, 28.0);
    let menu = MenuButton {
        class: DefaultClass,
        rect: menu_rect,
        icon: Some("item-icon"),
        label: "Normal",
        state: Interaction::NONE,
    };
    let with_icon = MenuButton::<DefaultClass>::layout(menu_rect, true, &menu_style);
    assert!(with_icon.icon_rect.is_some());
    assert!(with_icon.text_rect.x > with_icon.icon_rect.unwrap().max_x());
    assert!(with_icon.chevron_rect.x > with_icon.text_rect.max_x());
    assert_eq!(paint_in(&|ctx| { menu.paint(ctx, &theme); }).0.commands.len(), 4);
    let menu_plain = MenuButton { icon: None, label: "Multiply", ..menu };
    let without_icon = MenuButton::<DefaultClass>::layout(menu_rect, false, &menu_style);
    assert!(without_icon.icon_rect.is_none());
    assert_eq!(without_icon.text_rect.x, menu_rect.x + 8.0);
    assert_eq!(paint_in(&|ctx| { menu_plain.paint(ctx, &theme); }).0.commands.len(), 3);

    let toggle_rect = Rect::new(150.0, 150.0, 40.0, 20.0);
    let toggle_off = ToggleSwitch { class: DefaultClass, rect: toggle_rect, on: false, state: Interaction::NONE };
    let (list, _, _) = paint_in(&|ctx| toggle_off.paint(ctx, &theme));
    let (off_pill_fill, off_knob_x) = match (&list.commands[0], &list.commands[1]) {
        (DrawCmd::QuadSdf { fill, .. }, DrawCmd::QuadSdf { rect, .. }) => (*fill, rect.x),
        _ => panic!("expected two quads for toggle switch"),
    };
    assert_eq!(off_pill_fill, colors.control_fill.0);
    let toggle_on = ToggleSwitch { on: true, ..toggle_off };
    let (list, _, _) = paint_in(&|ctx| toggle_on.paint(ctx, &theme));
    let (on_pill_fill, on_knob_x) = match (&list.commands[0], &list.commands[1]) {
        (DrawCmd::QuadSdf { fill, .. }, DrawCmd::QuadSdf { rect, .. }) => (*fill, rect.x),
        _ => panic!("expected two quads for toggle switch"),
    };
    assert_eq!(on_pill_fill, colors.accent.0);
    assert!(on_knob_x > off_knob_x);

    let dots_h = GripDots::new(Rect::new(0.0, 0.0, 20.0, 30.0), true, colors.secondary_text, 1.5, 5.0);
    assert_eq!(paint_in(&|ctx| dots_h.paint(ctx)).0.commands.len(), 3);
    let dots_v = GripDots { horizontal: false, ..dots_h };
    assert_eq!(paint_in(&|ctx| dots_v.paint(ctx)).0.commands.len(), 3);
}

#[test]
fn window_controls_and_popup_scene_props_paint_scenes() {
    use crate::{
        DefaultClass, DefaultTheme, DefaultWindowControlClass, Interaction, MenuCatalog, MenuPopup,
        PaintCtx, SubtreeBuilder, SurfaceTone, TooltipCatalog, TooltipPopup,
    };

    let dark = DefaultTheme::dark();
    let light = DefaultTheme::light();
    let metrics = crate::WindowControlMetrics {
        tile: 36.0,
        margin: 6.0,
        spacing: crate::WINDOW_CONTROL_SPACING,
    };

    let paint_controls = |chrome: crate::WindowChromeState| {
        let buttons = metrics.buttons(1200.0, chrome);
        let mut out: SubtreeBuilder<crate::WindowControlButton, ()> =
            SubtreeBuilder::new([1200.0, 800.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        {
            let mut ctx = PaintCtx::from_builder(&mut out);
            crate::WindowControls {
                class_standard: DefaultWindowControlClass::Standard,
                class_close: DefaultWindowControlClass::Close,
                metrics,
                viewport_width: 1200.0,
                chrome,
            }
            .paint(&mut ctx, &dark, [Interaction::HOVER, Interaction::NONE, Interaction::PRESSED | Interaction::HOVER], false, |b| b);
        }
        (buttons, out.list)
    };
    let (buttons, list) = paint_controls(crate::WindowChromeState::default());
    assert_eq!(buttons.len(), 3);
    assert_eq!(list.commands.len(), 6);
    let (fullscreen_buttons, list) = paint_controls(crate::WindowChromeState::from_flags(
        false,
        true,
        crate::TiledEdges::default(),
        crate::WindowCapabilities::default(),
    ));
    assert!(fullscreen_buttons.is_empty());
    assert!(list.commands.is_empty());

    let menu_style = dark.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
    let menu: crate::PopupModel<&str, u32> = crate::PopupModel::from_sections(
        1,
        "edit",
        "Edit".into(),
        vec![
            vec![crate::PopupItemSpec {
                label: "Copy".into(),
                detail: None,
                picture: None,
                icon: None,
                icon_mark: None,
                filled_icon_choice: false,
                shortcut: Some("Ctrl+C".into()),
                tooltip: None,
                enabled: true,
                selected: Some(crate::ChoiceIndicator::Check(true)),
                heading: false,
                keep_open: false,
                has_submenu: false,
                submenu: Vec::new(),
                action: Some(1),
            }],
            vec![
                crate::PopupItemSpec {
                    label: "Transform".into(),
                    detail: None,
                    picture: None,
                    icon: None,
                    icon_mark: None,
                    filled_icon_choice: false,
                    shortcut: None,
                    tooltip: None,
                    enabled: false,
                    selected: None,
                    heading: false,
                    keep_open: false,
                    has_submenu: true,
                    submenu: Vec::new(),
                    action: None,
                },
                crate::PopupItemSpec {
                    label: "Paste".into(),
                    detail: None,
                    picture: None,
                    icon: None,
                    icon_mark: None,
                    filled_icon_choice: false,
                    shortcut: None,
                    tooltip: None,
                    enabled: true,
                    selected: None,
                    heading: false,
                    keep_open: false,
                    has_submenu: false,
                    submenu: Vec::new(),
                    action: Some(2),
                },
            ],
        ],
        Rect::new(20.0, 20.0, 80.0, 28.0),
        &menu_style,
        10,
    );
    let menu_scene = MenuPopup { class: DefaultClass, popup: &menu, scale: 2.0 }.scene(&dark, ctk_scene::CornerCurve::SQUIRCLE);
    assert!(menu_scene.full_redraw);
    assert_eq!(menu_scene.display_list.scale, 2.0);
    let hits = &menu_scene.hit_regions;
    let [width, height] = menu.logical_size.map(|n| n as f32);
    for item in &menu.items {
        let r = item.rect;
        assert!(hits.opaque_at([r.x + r.width / 2., r.y + r.height / 2.]));
    }
    for point in [[0.5, height / 2.], [width - 0.5, height / 2.], [width / 2., 0.5], [width / 2., height - 0.5]] {
        assert!(hits.opaque_at(point), "straight menu edge {point:?}");
    }
    for point in [[0.5, 0.5], [width - 0.5, height - 0.5], [-0.5, height / 2.], [width, height / 2.]] {
        assert!(!hits.opaque_at(point), "outside the rounded menu {point:?}");
    }
    let icons: Vec<&str> = menu_scene
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DrawCmd::Icon { icon, .. } => Some(icon.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(icons, vec!["check", "submenu-arrow"]);
    let texts: Vec<&str> = menu_scene
        .display_list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DrawCmd::TextRun(run) => Some(run.text.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["Copy", "Ctrl+C", "Transform", "Paste"]);

    let tip_style = light.tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let tooltip: crate::PopupModel<&str, u32> = crate::PopupModel::tooltip(
        2,
        "Item Tip".into(),
        Rect::new(40.0, 40.0, 24.0, 24.0),
        &tip_style,
        20,
    );
    let tooltip_scene = TooltipPopup { class: DefaultClass, popup: &tooltip, scale: 0.25 }.scene(&light, ctk_scene::CornerCurve::SQUIRCLE);
    assert_eq!(tooltip_scene.display_list.scale, 0.5);
    assert_eq!(tooltip_scene.display_list.commands.len(), 2);
    assert!(matches!(
        &tooltip_scene.display_list.commands[1],
        DrawCmd::TextRun(run) if run.text.as_ref() == "Item Tip" && run.align == TextAlign::Start
    ));
}

#[test]
fn retained_declared_a11y_translates_without_rebuild_and_clears_when_hidden() {
    use accesskit::{Node, NodeId, Role};
    use ctk_scene::{ClipTree, DisplayList, ScrollTree, Size, TransformTree};

    struct DeclCtx {
        visible: bool,
        translation: [f32; 2],
    }

    struct DeclComp;

    impl crate::Component for DeclComp {
        type Key = u32;
        type BuildCtx<'a> = DeclCtx;
        type EventCtx<'a> = DeclCtx;
        type Target = ();
        type Msg = ();

        fn key(&self) -> u32 { 1 }
        fn presence(&self, ctx: &DeclCtx) -> crate::Presence { if ctx.visible { crate::Presence::Live } else { crate::Presence::Hidden } }
        fn translation(&self, ctx: &DeclCtx) -> [f32; 2] { ctx.translation }


        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, (), u32>) {
            out.a11y(Some(NodeId(1)), NodeId(10), || {
                let mut btn = Node::new(Role::Button);
                btn.set_label("OK");
                btn.set_bounds(accesskit::Rect::new(10.0, 20.0, 90.0, 50.0));
                btn
            });
            out.request_focus(crate::FocusPriority::MODAL, NodeId(10));
        }
    }

    let mut host = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    host.push(DeclComp);

    let run_build = |host: &mut crate::Components<DeclComp>, ctx: &DeclCtx| {
        let mut transforms = TransformTree::new();
        let mut clips = ClipTree::new();
        let mut scrolls = ScrollTree::new();
        let mut list = DisplayList::new(Size::new(400.0, 300.0), 1.0);
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = crate::SubtreeSpliceTarget {
            transforms: &mut transforms,
            clips: &mut clips,
            effects: &mut ctk_scene::EffectTree::new(),
            damage: &mut Vec::new(),
            scrolls: &mut scrolls,
            list: &mut list,
            hits: &mut hits,
            hit_transforms: &mut Vec::new(),
            declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
        };
        host.build_scene(ctx, [400.0, 300.0], 1.0, &mut target);
    };

    let ctx0 = DeclCtx { visible: true, translation: [30.0, 40.0] };
    run_build(&mut host, &ctx0);
    assert_eq!(host.revision(&1), Some(1));
    let tree0 = host.build_accessibility(&ctx0, crate::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window));
    assert_eq!(tree0.focus, NodeId(10));
    let btn0 = &tree0.nodes.iter().find(|(id, _)| *id == NodeId(10)).unwrap().1;
    assert_eq!(btn0.bounds(), Some(accesskit::Rect::new(40.0, 60.0, 120.0, 90.0)));

    let ctx1 = DeclCtx { visible: true, translation: [100.0, 0.0] };
    run_build(&mut host, &ctx1);
    assert_eq!(host.revision(&1), Some(1));
    let tree1 = host.build_accessibility(&ctx1, crate::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window));
    let btn1 = &tree1.nodes.iter().find(|(id, _)| *id == NodeId(10)).unwrap().1;
    assert_eq!(btn1.bounds(), Some(accesskit::Rect::new(110.0, 20.0, 190.0, 50.0)));

    let ctx_hidden = DeclCtx { visible: false, translation: [0.0, 0.0] };
    run_build(&mut host, &ctx_hidden);
    let tree_hidden = host.build_accessibility(&ctx_hidden, crate::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window));
    assert!(!tree_hidden.nodes.iter().any(|(id, _)| *id == NodeId(10)));
    assert_eq!(tree_hidden.focus, NodeId(1));
}

#[test]
fn accessibility_nodes_are_built_only_while_accessibility_is_active() {
    use accesskit::{Node, NodeId, Role};
    use std::cell::Cell;

    struct DeclCtx;
    struct DeclComp(std::rc::Rc<Cell<u32>>);

    impl crate::Component for DeclComp {
        type Key = u32;
        type BuildCtx<'a> = DeclCtx;
        type EventCtx<'a> = DeclCtx;
        type Target = ();
        type Msg = ();

        fn key(&self) -> u32 { 1 }


        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, (), u32>) {
            out.a11y(Some(NodeId(1)), NodeId(10), || {
                self.0.set(self.0.get() + 1);
                Node::new(Role::Button)
            });
        }
    }

    let mut host = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    let count = std::rc::Rc::new(Cell::new(0));
    host.push(DeclComp(count.clone()));
    let ctx = DeclCtx;
    let build = |host: &mut crate::Components<DeclComp>| {
        let mut transforms = TransformTree::new();
        let mut clips = ClipTree::new();
        let mut scrolls = ScrollTree::new();
        let mut list = DisplayList::new(Size::new(400.0, 300.0), 1.0);
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = crate::SubtreeSpliceTarget {
            transforms: &mut transforms,
            clips: &mut clips,
            effects: &mut ctk_scene::EffectTree::new(),
            damage: &mut Vec::new(),
            scrolls: &mut scrolls,
            list: &mut list,
            hits: &mut hits,
            hit_transforms: &mut Vec::new(),
            declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
        };
        host.build_scene(&ctx, [400.0, 300.0], 1.0, &mut target);
    };
    let has_button = |host: &crate::Components<DeclComp>| {
        host.build_accessibility(&ctx, crate::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window))
            .nodes
            .iter()
            .any(|(id, _)| *id == NodeId(10))
    };

    assert!(!host.set_accessibility_active(false));
    build(&mut host);
    build(&mut host);
    assert_eq!((count.get(), host.revision(&1)), (0, Some(1)));

    assert!(host.set_accessibility_active(true));
    build(&mut host);
    build(&mut host);
    assert_eq!((count.get(), host.revision(&1)), (1, Some(2)));
    assert!(has_button(&host));

    assert!(!host.set_accessibility_active(false));
    build(&mut host);
    assert!(!host.set_accessibility_active(true));
    assert_eq!((count.get(), host.revision(&1)), (1, Some(2)));
    assert!(has_button(&host));
}

#[test]
fn components_dispatch_tracks_hover_pressed_and_focused_interaction() {
    use accesskit::{Action, ActionRequest, Node, NodeId, Role};
    use ctk_scene::{ClipTree, DisplayList, ScrollTree, Size, TransformTree};

    let mut host = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    let btn_rect = Rect::new(10.0, 10.0, 80.0, 30.0);
    let sl_rect = Rect::new(120.0, 10.0, 100.0, 30.0);
    host.push(ToyComponent::Button(ToyButton {
        rect: btn_rect,
        tx: TransformId::ROOT,
        node_id: NodeId(10),
        builds: 0,
        pointer_calls: 0,
        a11y_calls: 0,
    }));
    host.push(ToyComponent::Slider(ToySlider {
        rect: sl_rect,
        node_id: NodeId(20),
        dragging: false,
        builds: 0,
        pointer_calls: 0,
        a11y_calls: 0,
    }));

    let mut ctx = ToyCtx {
        button_radius: 1,
        slider_radius: 1,
        button_offset: [0.0, 0.0],
        slider: crate::Presence::Live,
        root_a11y: NodeId(1),
        label: "Apply",
        routed_events: 0,
    };
    let mut transforms = TransformTree::new();
    let mut clips = ClipTree::new();
    let mut scrolls = ScrollTree::new();
    let mut list = DisplayList::new(Size::new(300.0, 100.0), 1.0);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    let mut target = crate::SubtreeSpliceTarget {
        transforms: &mut transforms,
        clips: &mut clips,
        effects: &mut ctk_scene::EffectTree::new(),
        damage: &mut Vec::new(),
        scrolls: &mut scrolls,
        list: &mut list,
        hits: &mut hits,
        hit_transforms: &mut Vec::new(),
        declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
    };
    host.build_scene(&ctx, [300.0, 100.0], 1.0, &mut target);
    let _ = host.build_accessibility(
        &ctx,
        crate::TreeBuilder::new(NodeId(1), NodeId(1)),
        Node::new(Role::Window),
    );

    let ptr = |phase, pos| PointerEvent::mouse(MouseButton::Primary, phase, pos, [300.0, 100.0], 1);

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Move, [150.0, 20.0]));
    assert_eq!(host.interaction(&ToyKey::Slider), crate::Interaction::HOVER);
    assert_eq!(
        host.target_interaction(&ToyKey::Slider, &ToyTarget::SliderHit),
        crate::Interaction::HOVER
    );
    assert_eq!(host.interaction(&ToyKey::Button), crate::Interaction::NONE);

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Down, [150.0, 20.0]));
    assert_eq!(
        host.interaction(&ToyKey::Slider),
        crate::Interaction::HOVER | crate::Interaction::PRESSED | crate::Interaction::CONTACT
    );

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Move, [20.0, 20.0]));
    assert_eq!(host.interaction(&ToyKey::Slider), crate::Interaction::PRESSED);
    assert_eq!(host.interaction(&ToyKey::Button), crate::Interaction::NONE);

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Move, [160.0, 20.0]));
    assert_eq!(
        host.interaction(&ToyKey::Slider),
        crate::Interaction::HOVER | crate::Interaction::PRESSED
    );

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Up, [20.0, 20.0]));
    assert_eq!(host.interaction(&ToyKey::Slider), crate::Interaction::NONE);

    let focus_resp = host
        .route_accessibility_action(
            &mut ctx,
            &ActionRequest {
                action: Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: NodeId(10),
                data: None,
            },
        )
        .expect("focus action handled");
    assert!(focus_resp.consumed && focus_resp.last_focus() == Some(NodeId(10)));
    assert_eq!(
        host.interaction(&ToyKey::Button),
        crate::Interaction::FOCUSED | crate::Interaction::FOCUS_VISIBLE
    );
    assert!(host.focus_visible());
    assert_eq!(host.focused_node(), Some(NodeId(10)));
    let tree = host.build_accessibility(
        &ctx,
        crate::TreeBuilder::new(NodeId(1), NodeId(1)),
        Node::new(Role::Window),
    );
    assert_eq!(tree.focus, NodeId(10));

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Move, [30.0, 20.0]));
    assert_eq!(
        host.interaction(&ToyKey::Button),
        crate::Interaction::HOVER | crate::Interaction::FOCUSED | crate::Interaction::FOCUS_VISIBLE
    );
    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Down, [30.0, 20.0]));
    assert!(!host.focus_visible());
    assert_eq!(
        host.interaction(&ToyKey::Button),
        crate::Interaction::HOVER | crate::Interaction::FOCUSED
    );
    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Up, [30.0, 20.0]));

    let touch_down = PointerEvent::touch(1, PointerPhase::Down, [150.0, 20.0], [300.0, 100.0], 10);
    let _ = host.route_pointer(&mut ctx, &hits, touch_down);
    assert_eq!(host.interaction(&ToyKey::Slider), crate::Interaction::PRESSED | crate::Interaction::CONTACT);
    let touch_up = PointerEvent::touch(1, PointerPhase::Up, [150.0, 20.0], [300.0, 100.0], 11);
    let _ = host.route_pointer(&mut ctx, &hits, touch_up);
    assert_eq!(host.interaction(&ToyKey::Slider), crate::Interaction::NONE);

    let _ = host.route_pointer(&mut ctx, &hits, ptr(PointerPhase::Leave, [0.0, 0.0]));
    assert_eq!(host.interaction(&ToyKey::Button), crate::Interaction::FOCUSED);
}

fn text_key(keysym: u32, utf8: &str, ctrl: bool, shift: bool) -> crate::KeyPress {
    crate::KeyPress { keysym, utf8: utf8.into(), modifiers: crate::KeyModifiers { ctrl, shift, ..Default::default() } }
}

fn typed(field: &mut crate::TextField, text: &str) {
    for c in text.chars() { let _ = field.key(&text_key(c as u32, &c.to_string(), false, false)); }
}

fn copied(field: &mut crate::TextField) -> Vec<Effect> { field.key(&text_key(0x63, "", true, false)).effects_vec() }

#[test]
fn t2_caret_insert_delete_home_end_shift_arrows_and_select_all() {
    use crate::text_edit::{KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_END, KEYSYM_HOME, KEYSYM_LEFT, KEYSYM_RIGHT};
    let mut field = crate::TextField::default();
    field.open("abc", 13.0, 1.0);
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    typed(&mut field, "d");
    let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
    typed(&mut field, "x");
    assert_eq!(field.value(), "xabcd");
    let _ = field.key(&text_key(KEYSYM_RIGHT, "", false, false));
    let _ = field.key(&text_key(KEYSYM_BACKSPACE, "", false, false));
    let _ = field.key(&text_key(KEYSYM_DELETE, "", false, false));
    assert_eq!(field.value(), "xcd");
    let _ = field.key(&text_key(KEYSYM_END, "", false, true));
    assert_eq!(copied(&mut field), [Effect::WriteClipboardText("cd".into())]);
    let _ = field.key(&text_key(KEYSYM_LEFT, "", false, true));
    assert_eq!(copied(&mut field), [Effect::WriteClipboardText("c".into())]);
    let _ = field.key(&text_key(0x61, "a", true, false));
    assert_eq!(copied(&mut field), [Effect::WriteClipboardText("xcd".into())]);
}

#[test]
fn t4_ctrl_arrows_move_and_select_by_word_and_ctrl_backspace_deletes_the_previous_word() {
    use crate::text_edit::{KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_END, KEYSYM_HOME, KEYSYM_LEFT, KEYSYM_RIGHT};
    let mut field = crate::TextField::default();
    field.open("red green blue", 13.0, 1.0);
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    let _ = field.key(&text_key(KEYSYM_LEFT, "", true, true));
    assert_eq!(copied(&mut field), [Effect::WriteClipboardText("blue".into())]);
    let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
    let _ = field.key(&text_key(KEYSYM_RIGHT, "", true, false));
    let _ = field.key(&text_key(KEYSYM_RIGHT, "", true, true));
    assert_eq!(copied(&mut field), [Effect::WriteClipboardText(" green".into())]);
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    let _ = field.key(&text_key(KEYSYM_LEFT, "", true, false));
    typed(&mut field, "x");
    assert_eq!(field.value(), "red green xblue");
    let _ = field.key(&text_key(KEYSYM_BACKSPACE, "", true, false));
    assert_eq!(field.value(), "red green blue");
    let _ = field.key(&text_key(KEYSYM_BACKSPACE, "", true, false));
    assert_eq!(field.value(), "red blue");
    let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
    let _ = field.key(&text_key(KEYSYM_DELETE, "", true, false));
    assert_eq!(field.value(), "blue");
}

#[test]
fn t3_pointer_drag_double_click_triple_click_and_shift_click_select() {
    use crate::{Component, ComponentInput, Components, LeafOffers, MouseButton, OwnedHits, PaintCtx, PointerEvent, RoutedHit, TapBinding};
    struct FieldRig(crate::TextField);
    impl Component for FieldRig {
        type Key = u8;
        type Target = u8;
        type Msg = crate::TextFieldEvent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
            match input {
                ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                ComponentInput::Key(key, _) => self.0.key(key),
                _ => Update::ignored(),
            }
        }
    }
    let rect = Rect::new(0.0, 0.0, 400.0, 24.0);
    let mut field = crate::TextField::default();
    field.place(Some(rect));
    field.open("red green blue", 13.0, 1.0);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(FieldRig(field));
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(rect, true, None, 1, 1);
    let at = |comps: &mut Components<FieldRig>, phase, x: f32, ns: u64, shift: bool| {
        let event = PointerEvent::mouse(MouseButton::Primary, phase, [x, 12.0], [400.0, 24.0], ns)
            .with_modifiers(crate::KeyModifiers { shift, ..Default::default() });
        let hit = hits.routed_hit_scrolled(event.pos, &[]);
        let _ = comps.route_mounted_pointer(&mut (), &hits, &[], event, hit);
    };
    let copy_sel = |comps: &mut Components<FieldRig>| {
        let k = text_key(0x63, "", true, false);
        comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec()
    };
    at(&mut comps, PointerPhase::Down, 0.0, 1_000_000_000, false);
    at(&mut comps, PointerPhase::Move, 200.0, 1_010_000_000, false);
    at(&mut comps, PointerPhase::Up, 200.0, 1_020_000_000, false);
    assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("red green blue".into())]);
    let ms = 1_000_000;
    at(&mut comps, PointerPhase::Down, 40.0, 3_000 * ms, false);
    at(&mut comps, PointerPhase::Up, 40.0, 3_010 * ms, false);
    at(&mut comps, PointerPhase::Down, 40.0, 3_100 * ms, false);
    at(&mut comps, PointerPhase::Up, 40.0, 3_110 * ms, false);
    assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("green".into())]);
    at(&mut comps, PointerPhase::Down, 40.0, 3_200 * ms, false);
    at(&mut comps, PointerPhase::Up, 40.0, 3_210 * ms, false);
    assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("red green blue".into())]);
    at(&mut comps, PointerPhase::Down, 1.0, 6_000 * ms, false);
    at(&mut comps, PointerPhase::Up, 1.0, 6_010 * ms, false);
    at(&mut comps, PointerPhase::Down, 200.0, 7_000 * ms, true);
    at(&mut comps, PointerPhase::Up, 200.0, 7_010 * ms, true);
    assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("red green blue".into())]);
}

#[test]
fn return_in_a_search_field_ends_editing_under_an_on_screen_keyboard_and_keeps_the_query() {
    use crate::text_edit::KEYSYM_RETURN;
    use crate::{Component, ComponentInput, Components, ImeEvent, LeafOffers, MouseButton, OwnedHits, PaintCtx, PointerEvent, RoutedHit, TapBinding, TextFieldEvent, TextFieldKind, UpdateOp};
    struct FieldRig(crate::TextField, Vec<TextFieldEvent>);
    impl Component for FieldRig {
        type Key = u8;
        type Target = u8;
        type Msg = TextFieldEvent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<TextFieldEvent> {
            let update = match input {
                ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                ComponentInput::Key(key, _) => self.0.key(key),
                ComponentInput::Ime(ime) => self.0.ime(ime),
                ComponentInput::FocusLost(node) => self.0.blur(node),
                _ => Update::ignored(),
            };
            self.1.extend(update.intents_iter().cloned());
            update
        }
    }
    let node = accesskit::NodeId(7);
    let rect = Rect::new(0.0, 0.0, 400.0, 24.0);
    let enter = text_key(KEYSYM_RETURN, "", false, false);
    for (kind, ends_editing) in [(TextFieldKind::Search, true), (TextFieldKind::Text, false)] {
        for (composing, keyboard) in [(false, true), (true, true), (false, false)] {
            let mut field = crate::TextField::new(kind);
            field.set_node(node);
            field.place(Some(rect));
            field.open("", 13.0, 1.0);
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(FieldRig(field, Vec::new()));
            comps.focus_mut().set_on_screen_keyboard(keyboard);
            let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
            hits.push(rect, true, None, 1, 1);
            for (phase, ns) in [(PointerPhase::Down, 1_000_000_000), (PointerPhase::Up, 1_010_000_000)] {
                let event = PointerEvent::mouse(MouseButton::Primary, phase, [10.0, 12.0], [400.0, 24.0], ns);
                let hit = hits.routed_hit_scrolled(event.pos, &[]);
                let _ = comps.route_mounted_pointer(&mut (), &hits, &[], event, hit);
            }
            assert_eq!(comps.focused_node(), Some(node), "{kind:?}: a press focuses the field");
            let ime = |comps: &mut Components<FieldRig>, ime: ImeEvent| {
                let _ = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Ime(&ime));
            };
            ime(&mut comps, ImeEvent { commit: Some("blur".into()), ..ImeEvent::default() });
            if composing { ime(&mut comps, ImeEvent { preedit: Some("ink".into()), preedit_cursor: Some((3, 3)), ..ImeEvent::default() }); }
            let out = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&enter, crate::KeyPhase::Down(None)));
            let case = format!("{kind:?} composing={composing} keyboard={keyboard}");
            assert_eq!(out.ops.iter().any(|op| matches!(op, UpdateOp::Blur(n) if *n == node)), ends_editing && !composing, "{case}: {:?}", out.ops);
            let blurs = ends_editing && !composing && keyboard;
            assert_eq!(comps.focused_node(), (!blurs).then_some(node), "{case}: Return ends editing only in a search field under an on-screen keyboard");
            assert!(out.ime_changed, "{case}: the host rereads the text input state");
            let rig = comps.get(&1).expect("field rig");
            assert_eq!(rig.0.value(), "blur", "{case}: the query stays");
            assert!(rig.0.is_open(), "{case}: the field stays open");
            assert_eq!(rig.1.iter().any(|e| matches!(e, TextFieldEvent::Blurred(text) if text == "blur")), blurs, "{case}: {:?}", rig.1);
        }
    }
}

#[test]
fn t7_long_text_scrolls_to_reveal_the_caret_and_clips_to_the_field() {
    use crate::text_edit::{KEYSYM_END, KEYSYM_HOME};
    use crate::{DefaultClass, DefaultTheme, Interaction, MouseButton, PaintCtx, PointerEvent};
    let rect = Rect::new(10., 0., 80., 28.);
    let theme = DefaultTheme::dark();
    let mut field = crate::TextField::default();
    field.place(Some(rect));
    field.open("a long layer name that overflows the field", 13.0, 1.0);
    let paint = |field: &crate::TextField| {
        let mut out: SubtreeBuilder<(), ()> = SubtreeBuilder::new([120., 40.], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut out);
        crate::TextFieldView { class: DefaultClass, field, rect, state: Interaction::FOCUSED, placeholder: None, invalid: false }.paint(&mut ctx, &theme);
        let run = out.list.commands.iter().find_map(|c| if let DrawCmd::TextRun(r) = c { Some(r.rect) } else { None }).unwrap();
        let caret = out.list.commands.iter().filter_map(|c| if let DrawCmd::QuadSdf { rect, .. } = c { Some(*rect) } else { None }).next_back().unwrap();
        (run, caret)
    };
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    let (run, caret) = paint(&field);
    assert!(run.x < rect.x - 100.0, "the run scrolls left to show the end: {run:?}");
    assert!(caret.x >= rect.x && caret.max_x() <= rect.max_x(), "the caret stays inside the field: {caret:?}");
    let click = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [caret.x, 14.0], [120., 40.], 1);
    let _ = field.pointer(&click, true);
    let _ = field.pointer(&PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [caret.x, 14.0], [120., 40.], 2), true);
    typed(&mut field, "!");
    assert_eq!(field.value(), "a long layer name that overflows the field!");
    let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
    let (run, caret) = paint(&field);
    assert!(run.x > rect.x && run.x < caret.x + 1.0, "Home scrolls back to the start: {run:?} {caret:?}");

    for name in ["سماء", "سماء الليل فوق البحر والمدينة القديمة"] {
        field.open(name, 13.0, 1.0);
        let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
        let (run, caret) = paint(&field);
        assert!((run.max_x() - caret.x).abs() < 3.0 && caret.max_x() <= rect.max_x(), "right-to-left words end at their caret: {run:?} {caret:?}");
    }
}

#[test]
fn l5_scrub_drag_reports_raw_pixels_once_past_the_shared_slop() {
    let at = |y: f32| PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [10.0, y], [100.0; 2], 0);
    let slop = at(0.0).slop();
    let mut drag = crate::ScrubDrag::press(&at(50.0));
    assert_eq!(drag.drag(&at(50.0 - slop * 0.5)), None);
    assert!(!drag.moved());
    assert_eq!(drag.drag(&at(50.0 - slop)), Some(slop));
    assert_eq!(drag.drag(&at(52.0)), Some(-2.0), "once moved, returning inside the slop keeps scrubbing");
    assert!(drag.moved());
    assert_eq!(drag.pixels(40.0), 10.0);
}

#[test]
fn t6_ctrl_z_undoes_and_ctrl_shift_z_or_ctrl_y_redoes_edits_inside_a_field() {
    use crate::text_edit::{KEYSYM_BACKSPACE, KEYSYM_END, KEYSYM_HOME};
    let undo = text_key(0x7a, "", true, false);
    let mut field = crate::TextField::default();
    field.open("Layer", 13.0, 1.0);
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    typed(&mut field, " one");
    let _ = field.key(&text_key(KEYSYM_HOME, "", false, false));
    typed(&mut field, "My ");
    assert_eq!(field.value(), "My Layer one");
    let undone = field.key(&undo);
    assert_eq!(field.value(), "Layer one");
    assert!(undone.intents_iter().any(|event| *event == crate::TextFieldEvent::Edited("Layer one".into())));
    let _ = field.key(&undo);
    assert_eq!(field.value(), "Layer");
    let _ = field.key(&text_key(0x5a, "", true, true));
    assert_eq!(field.value(), "Layer one");
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    let _ = field.key(&text_key(KEYSYM_BACKSPACE, "", true, false));
    let _ = field.ime(&crate::ImeEvent { commit: Some("two".into()), ..Default::default() });
    assert_eq!(field.value(), "Layer two");
    let _ = field.key(&undo);
    assert_eq!(field.value(), "Layer ");
    let _ = field.key(&undo);
    assert_eq!(field.value(), "Layer one");
    let _ = field.key(&text_key(0x79, "", true, false));
    assert_eq!(field.value(), "Layer ");
    typed(&mut field, "x");
    let _ = field.key(&text_key(0x79, "", true, false));
    assert_eq!(field.value(), "Layer x");
}

#[test]
fn text_fields_edit_with_the_primary_modifier_of_the_keyboard() {
    use crate::text_edit::{KEYSYM_BACKSPACE, KEYSYM_END, KEYSYM_LEFT};
    use crate::PrimaryModifier::{Command, Control};
    let node = accesskit::NodeId(7);
    for primary_modifier in [Control, Command] {
        let key = |keysym, modifiers| crate::KeyPress { keysym, utf8: String::new(), modifiers };
        let primary = |keysym, shift| key(keysym, crate::KeyModifiers { shift, ..crate::KeyModifiers::press_primary(primary_modifier) });
        let word = |keysym, shift| key(keysym, crate::KeyModifiers { shift, ..crate::KeyModifiers::press_word(primary_modifier) });
        let other = |keysym, shift| key(keysym, crate::KeyModifiers {
            ctrl: primary_modifier == Command, logo: primary_modifier == Control, shift, primary_modifier, ..Default::default()
        });
        let copied = |field: &mut crate::TextField| field.key(&primary(0x63, false)).effects_vec();
        let mut field = crate::TextField::default();
        field.set_node(node);
        field.open("red green blue", 13.0, 1.0);
        let _ = field.key(&key(KEYSYM_END, crate::KeyModifiers::default()));
        let _ = field.key(&other(0x61, false));
        assert_eq!(copied(&mut field), [], "{primary_modifier:?}: the other modifier does not select all");
        let _ = field.key(&primary(0x61, false));
        assert_eq!(copied(&mut field), [Effect::WriteClipboardText("red green blue".into())], "{primary_modifier:?}");
        assert_eq!(field.key(&other(0x76, false)).effects_vec(), [], "{primary_modifier:?}: the other modifier does not paste");
        assert_eq!(field.key(&primary(0x76, false)).effects_vec(), [Effect::ReadClipboardText(node)], "{primary_modifier:?}");
        let cut = field.key(&primary(0x78, false));
        assert_eq!((field.value().as_str(), cut.effects_vec()), ("", vec![Effect::WriteClipboardText("red green blue".into())]), "{primary_modifier:?}");
        let _ = field.key(&primary(0x7a, false));
        assert_eq!(field.value(), "red green blue", "{primary_modifier:?}: undo");
        let _ = field.key(&primary(0x5a, true));
        assert_eq!(field.value(), "", "{primary_modifier:?}: redo");
        let _ = field.key(&primary(0x7a, false));
        let _ = field.key(&other(0x7a, false));
        assert_eq!(field.value(), "red green blue", "{primary_modifier:?}: the other modifier does not undo");
        let _ = field.key(&key(KEYSYM_END, crate::KeyModifiers::default()));
        let _ = field.key(&other(KEYSYM_LEFT, true));
        assert_eq!(copied(&mut field), [Effect::WriteClipboardText("e".into())], "{primary_modifier:?}: the other modifier moves by a character");
        let _ = field.key(&word(KEYSYM_LEFT, true));
        assert_eq!(copied(&mut field), [Effect::WriteClipboardText("blue".into())], "{primary_modifier:?}: the word modifier selects by word");
        let _ = field.key(&key(KEYSYM_END, crate::KeyModifiers::default()));
        let _ = field.key(&word(KEYSYM_BACKSPACE, false));
        assert_eq!(field.value(), "red green ", "{primary_modifier:?}: the word modifier deletes a word");
    }
}

#[test]
fn t5_ctrl_insert_copies_shift_insert_pastes_and_shift_delete_cuts() {
    use crate::text_edit::{KEYSYM_DELETE, KEYSYM_INSERT};
    let node = accesskit::NodeId(7);
    let mut field = crate::TextField::default();
    field.set_node(node);
    field.open("Layer name", 13.0, 1.0);
    assert_eq!(field.key(&text_key(KEYSYM_INSERT, "", true, false)).effects_vec(), [Effect::WriteClipboardText("Layer name".into())]);
    assert_eq!(field.key(&text_key(KEYSYM_INSERT, "", false, true)).effects_vec(), [Effect::ReadClipboardText(node)]);
    let cut = field.key(&text_key(KEYSYM_DELETE, "", false, true));
    assert_eq!((cut.effects_vec(), field.value()), (vec![Effect::WriteClipboardText("Layer name".into())], String::new()));
    assert!(field.key(&text_key(KEYSYM_INSERT, "", false, false)).effects_vec().is_empty());
}

#[test]
fn a5_text_field_exposes_its_caret_selection_and_character_geometry() {
    use crate::text_edit::{KEYSYM_END, KEYSYM_LEFT};
    let node = accesskit::NodeId(7);
    let run_id = crate::a11y::text_run_id(node);
    let bounds = Rect::new(10., 0., 200., 28.);
    crate::style::text_measure::shared_resident_fonts().wait_until_ready();
    let mut field = crate::TextField::default();
    field.set_node(node);
    field.place(Some(bounds));
    field.open("Iñk mé", 13.0, 1.0);
    let _ = field.key(&text_key(KEYSYM_END, "", false, false));
    let _ = field.key(&text_key(KEYSYM_LEFT, "", false, true));
    let _ = field.key(&text_key(KEYSYM_LEFT, "", false, true));
    let input = field.accessibility("field", "Name", bounds, false);
    let at = |character_index| accesskit::TextPosition { node: run_id, character_index };
    assert_eq!(input.text_selection(), Some(&accesskit::TextSelection { anchor: at(6), focus: at(4) }));
    let run = field.text_run(bounds);
    assert_eq!(run.role(), accesskit::Role::TextRun);
    assert_eq!(run.character_lengths(), [1, 2, 1, 1, 1, 2]);
    let (positions, widths) = (run.character_positions().unwrap(), run.character_widths().unwrap());
    assert_eq!((positions.len(), widths.len()), (6, 6));
    assert!(positions.windows(2).all(|pair| pair[1] > pair[0]), "{positions:?}");
    assert!(widths.iter().all(|width| *width > 0.0), "{widths:?}");
    assert!(widths[4] > widths[0], "m is wider than I: {widths:?}");
}

#[test]
fn t5p_a_new_selection_becomes_the_primary_selection_and_a_middle_click_pastes_it() {
    use crate::text_edit::KEYSYM_END;
    use crate::{Component, ComponentInput, Components, LeafOffers, MouseButton, OwnedHits, PaintCtx, PointerEvent, RoutedHit, TapBinding};
    struct FieldRig(crate::TextField);
    impl Component for FieldRig {
        type Key = u8;
        type Target = u8;
        type Msg = crate::TextFieldEvent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
            match input {
                ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                ComponentInput::Key(key, _) => self.0.key(key),
                ComponentInput::Ime(ime) => self.0.ime(ime),
                _ => Update::ignored(),
            }
        }
    }
    let node = accesskit::NodeId(7);
    let rect = Rect::new(0.0, 0.0, 400.0, 24.0);
    let mut field = crate::TextField::default();
    field.set_node(node);
    field.place(Some(rect));
    field.open("red green blue", 13.0, 1.0);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(FieldRig(field));
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(rect, true, None, 1, 1);
    let ms = 1_000_000;
    let at = |comps: &mut Components<FieldRig>, button, phase, x: f32, ns: u64| {
        let ev = PointerEvent::mouse(button, phase, [x, 12.0], [400.0, 24.0], ns);
        let hit = hits.routed_hit_scrolled(ev.pos, &[]);
        comps.route_mounted_pointer(&mut (), &hits, &[], ev, hit).0.effects_vec()
    };
    at(&mut comps, MouseButton::Primary, PointerPhase::Down, 40.0, 1_000 * ms);
    assert!(at(&mut comps, MouseButton::Primary, PointerPhase::Up, 40.0, 1_010 * ms).is_empty(), "a click that selects nothing leaves the primary selection alone");
    at(&mut comps, MouseButton::Primary, PointerPhase::Down, 40.0, 1_100 * ms);
    assert_eq!(at(&mut comps, MouseButton::Primary, PointerPhase::Up, 40.0, 1_110 * ms), [Effect::WritePrimaryText("green".into())]);
    let send_key = |comps: &mut Components<FieldRig>, k: crate::KeyPress| {
        comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec()
    };
    assert_eq!(send_key(&mut comps, text_key(KEYSYM_END, "", false, true)), [Effect::WritePrimaryText("green blue".into())]);
    assert!(send_key(&mut comps, text_key(KEYSYM_END, "", false, true)).is_empty(), "an unchanged selection is not written again");
    assert_eq!(at(&mut comps, MouseButton::Middle, PointerPhase::Down, 1.0, 5_000 * ms), [Effect::ReadPrimaryText(node)]);
    let ime = crate::ImeEvent { commit: Some("pale ".into()), ..Default::default() };
    let _ = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Ime(&ime));
    assert_eq!(comps.iter().next().unwrap().0.value(), "pale red green blue", "the primary text lands where the middle click put the caret");
}

#[test]
fn text_field_copies_cuts_and_pastes_through_clipboard_effects() {
    use crate::{ImeEvent, KeyModifiers, KeyPress};
    let node = accesskit::NodeId(7);
    let mut field = crate::TextField::default();
    field.set_node(node);
    field.open("Layer name", 13.0, 1.0);
    let shortcut = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };
    let _ = field.key(&shortcut(0x61));
    assert_eq!(field.key(&shortcut(0x63)).effects_vec(), [Effect::WriteClipboardText("Layer name".into())]);
    let cut = field.key(&shortcut(0x78));
    assert_eq!((cut.effects_vec(), field.value()), (vec![Effect::WriteClipboardText("Layer name".into())], String::new()));
    assert!(cut.intents_iter().any(|event| *event == crate::TextFieldEvent::Edited(String::new())));
    assert_eq!(field.key(&shortcut(0x76)).effects_vec(), [Effect::ReadClipboardText(node)]);
    let _ = field.ime(&ImeEvent { commit: Some("Two\nlines".into()), ..Default::default() });
    assert_eq!(field.value(), "Twolines");
}

#[test]
fn mounted_text_input_uses_its_measured_line_for_static_and_editable_text() {
    use crate::{DefaultClass, DefaultTheme, Interaction, PaintCtx, SurfaceTone, TextInput, TextInputCatalog};
    use ctk_scene::TextBaseline;
    let rect = Rect::new(2., 5., 120., 37.);
    let theme = DefaultTheme::dark();
    let style = theme.text_input_style(DefaultClass, crate::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::NONE);
    let mut out: SubtreeBuilder<(), ()> = SubtreeBuilder::new([160., 64.], 1.5, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let mut ctx = PaintCtx::from_builder(&mut out);
    TextInput { class: DefaultClass, rect, text: "Opacity", placeholder: None, state: Interaction::NONE }.paint(&mut ctx, &theme);
    let mut field = crate::TextField::default();
    field.open("Opacity", 13.0, 1.5);
    crate::TextFieldView { class: DefaultClass, field: &field, rect, state: Interaction::FOCUSED, placeholder: None, invalid: false }.paint(&mut ctx, &theme);
    let mut runs = out.list.commands.iter().filter_map(|c| if let DrawCmd::TextRun(r) = c { Some(r) } else { None });
    let run = runs.next().unwrap();
    let editing = runs.next().unwrap();
    assert_eq!((editing.rect, editing.baseline, editing.style()), (run.rect, run.baseline, run.style()));
    assert_eq!(run.rect, crate::widget::text_input::editor_line_rect(rect, style));
    assert_eq!(run.rect.y + run.rect.height * 0.5, rect.y + rect.height * 0.5);
    assert_eq!(run.style().line_height, ctk_scene::TextStyle::from(style.text).line_height);
    assert_eq!(run.baseline, TextBaseline::ControlCenter);
}

#[test]
fn paint_ctx_with_scroll_emits_widgets_and_offsets_hits_automatically() {
    use crate::{
        DefaultClass, DefaultSliderClass, DefaultTheme, Interaction, LabeledSlider, MenuButton,
        PaintCtx, SubtreeBuilder,
    };

    let theme = DefaultTheme::dark();
    let pool = crate::StableTransformPool::<u32>::new();
    let mut out: SubtreeBuilder<u32, u8> = SubtreeBuilder::new([300.0, 200.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let scroll_id = {
        let mut ctx = PaintCtx::from_builder(&mut out);
        let root_clip = ctx.push_clip(None, Rect::new(0.0, 0.0, 300.0, 200.0), Radii::ZERO, TransformId::ROOT);
        ctx.clip = Some(root_clip);
        ctx.with_scroll(
            &pool,
            crate::ScrollSpec { key: 1, viewport: Rect::new(0.0, 0.0, 260.0, 100.0), content_height: 300.0, offset_y: 40.0, axis: contact_gestures::Axis::Vertical },
            |_, _| 99,
            |ctx, scope| {
            assert_eq!(scope.offset_y, 40.0);
            let slider_r = Rect::new(0.0, 50.0, 240.0, 36.0);
            let thumb_tx = ctx.slider_thumb(&pool, 2, slider_r, false, 0.5);
            let layout = LabeledSlider {
                class: DefaultSliderClass::Labeled,
                label: "Size",
                readout: "14 px",
                fill: 0.5,
                rect: slider_r,
                thumb_transform: thumb_tx,
                state: Interaction::NONE,
            }
            .paint(ctx, &theme);
            assert!(layout.track_rect.width > 0.0);
            assert_ne!(thumb_tx, TransformId::ROOT);
            let btn_r = Rect::new(0.0, 90.0, 240.0, 28.0);
            let _ = MenuButton {
                class: DefaultClass,
                rect: btn_r,
                icon: Some("icon"),
                label: "Action",
                state: Interaction::NONE,
            }
            .paint(ctx, &theme);
            let emitted = ctx.hit(btn_r, 7).expect("in-viewport scrolled hit");
            assert_eq!(emitted.y, 50.0);
            assert!(ctx.hit(Rect::new(0.0, 250.0, 240.0, 20.0), 8).is_none());
            scope.scroll_id
        })
    };
    assert!(out.hits.iter_entries().any(|(_, sid, t)| sid == Some(scroll_id) && *t == 99));
    assert!(out.hits.iter_entries().any(|(_, sid, t)| sid == Some(scroll_id) && *t == 7));
    assert!(!out.list.commands.is_empty());
}

#[test]
fn a11y_slider_helpers_populate_bounds_and_actions() {
    use accesskit::{Action, Role};

    let spec = crate::a11y::SliderA11ySpec {
        author_id: "opacity-slider",
        label: "Opacity",
        value: 0.75,
        min: 0.0,
        max: 1.0,
        step: 0.001,
        hit_rect: Rect::new(10.0, 4.0, 100.0, 32.0),
        track: Rect::new(10.0, 20.0, 100.0, 12.0),
    };
    let slider = crate::a11y::slider_node(&spec);
    assert_eq!(slider.role(), Role::Slider);
    assert_eq!(slider.author_id(), Some("opacity-slider"));
    assert_eq!(slider.numeric_value(), Some(0.75));
    assert_eq!(slider.numeric_value_step(), Some(spec.step));
    assert!(slider.supports_action(Action::SetValue));
    let input = crate::a11y::value_input_node("opacity", "Edit Opacity", "75%", spec.hit_rect, true);
    assert_eq!(input.role(), Role::TextInput);
    assert_eq!(input.label(), Some("Edit Opacity"));
    assert_eq!(input.bounds(), Some(crate::a11y::ak_rect(spec.hit_rect)));
    assert_eq!(input.value(), Some("75%"));
    assert_eq!(
        crate::a11y::union_non_empty(Rect::ZERO, Rect::new(5.0, 6.0, 10.0, 20.0)),
        Rect::new(5.0, 6.0, 10.0, 20.0)
    );
    assert_eq!(crate::a11y::index_in_range(accesskit::NodeId(205), 200, 10), Some(5));
    assert_eq!(crate::a11y::index_in_range(accesskit::NodeId(210), 200, 10), None);
    assert_eq!(crate::a11y::slugify_camel("FitCanvas"), "fit_canvas");
    assert_eq!(crate::a11y::slugify_kebab("menu-", "Save As..."), "menu-save-as");
    let toggle = crate::a11y::toggle_button("t", "Toggle", spec.hit_rect, true, true);
    assert_eq!(toggle.toggled(), Some(accesskit::Toggled::True));
    let focusable = crate::a11y::focusable_node(Role::Splitter, "sp", "", spec.hit_rect);
    assert_eq!(focusable.label(), None);
    assert!(focusable.supports_action(Action::Focus));
    use crate::a11y::SliderAction;
    let set_req = accesskit::ActionRequest {
        action: Action::SetValue,
        target_tree: accesskit::TreeId::ROOT,
        target_node: accesskit::NodeId(1),
        data: Some(accesskit::ActionData::NumericValue(1.5)),
    };
    assert_eq!(SliderAction::from_request(&set_req), Some(SliderAction::Set(1.5)));
    let inc_req = accesskit::ActionRequest {
        action: Action::Increment,
        target_tree: accesskit::TreeId::ROOT,
        target_node: accesskit::NodeId(1),
        data: None,
    };
    assert_eq!(SliderAction::from_request(&inc_req), Some(SliderAction::Step(1)));
    assert_eq!(SliderAction::from_request(&accesskit::ActionRequest { action: Action::Increment, ..set_req }), None);
}

#[test]
fn scene_assembly_finalizes_damage_and_effects() {
    let mut assembly = crate::SceneAssembly::<u32, u8>::new(TransformTree::new(), [400.0, 300.0], 1.0, 15.0, ctk_scene::CornerCurve::SQUIRCLE);
    assembly.hits.push(Rect::new(10.0, 10.0, 80.0, 40.0), true, None, 1u8, 42u32);

    let mut motion = CompositorMotionState::new();
    let mut damage = crate::PodDamageTracker::new();
    damage.begin_frame();
    let (scene, hits) = assembly.finalize([400.0, 300.0], 7, false, 0, &mut damage, &mut motion);
    assert!(scene.full_redraw);
    assert_eq!(hits.iter().count(), 1);
}

#[test]
fn mounted_scroll_viewports_preserve_paint_order_and_route_reused_keys_to_the_hit_scroll() {
    let mut scrolls = ctk_scene::ScrollTree::new();
    let node = ScrollNode {
        offset: SyncedScrollOffset::new([0.0, 10.0]),
        content_size: Size::new(100.0, 300.0),
        viewport_size: Size::new(100.0, 100.0),
        transform: TransformId::ROOT,
    };
    let lower = scrolls.push(node);
    let upper = scrolls.push(ScrollNode { offset: SyncedScrollOffset::new([0.0, 20.0]), ..node });
    let idle = scrolls.push(ScrollNode { content_size: node.viewport_size, offset: SyncedScrollOffset::default(), ..node });
    let key = ScrollAreaKey(1);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_scroll_viewport(Rect::new(0., 0., 100., 100.), lower, 1, key);
    hits.push_scroll_viewport(Rect::new(50., 0., 100., 100.), upper, 2, key);
    hits.push_scroll_viewport(Rect::new(0., 0., 100., 100.), idle, 3, ScrollAreaKey(2));
    hits.push(Rect::new(0., 0., 200., 100.), true, Some(upper), 4, key);
    let bindings = hits.scroll_bindings(&scrolls, |key| Some(*key));
    for (point, owner, scroll) in [([20., 10.], 1, lower), ([70., 10.], 2, upper)] {
        let (hit, hit_key, binding) = bindings.hit_test(point).unwrap();
        assert_eq!((hit.owner, hit_key, binding.scroll_id), (owner, key, scroll));
    }
    assert!(bindings.hit_test([170., 10.]).is_none());
    assert_eq!(bindings.get(&key).unwrap().scroll_id, upper);
    let direct = bindings.direct_targets(|_| 50.);
    assert_eq!(direct.iter().map(|t| t.scroll_id).collect::<Vec<_>>(), [lower, upper]);
    let mut offsets = Vec::new();
    bindings.fill_hit_offsets(|k| ((k == key).then_some(50.), false), &mut offsets);
    assert_eq!(offsets.iter().map(|o| o.delta_y).collect::<Vec<_>>(), [-40., -30., 0.]);
}

#[test]
fn double_click_tracker_matches_target_interval_and_distance() {
    let mut tracker = contact_gestures::TapSequence::new();
    let spec = crate::TapBinding::CONTROL.resolve_spec(
        PointerSource::Mouse { button: MouseButton::Primary },
        [400.0, 800.0],
        contact_gestures::Policy::logical(1.0),
        crate::DoubleClickPolicy::default(),
    );
    let click = |tracker: &mut contact_gestures::TapSequence<u32>, target: u32, pos: [f32; 2], ns: u64| {
        assert_eq!(tracker.down(target, contact_gestures::TapDevice::Mouse, 0, pos, ns, spec), None);
        tracker.up(contact_gestures::TapDevice::Mouse, 0, pos, ns + 10, true).is_some()
    };
    assert!(!click(&mut tracker, 1, [10.0, 10.0], 1_000));
    assert!(!click(&mut tracker, 2, [10.0, 10.0], 2_000));
    assert!(click(&mut tracker, 2, [12.0, 11.0], 3_000));
    assert!(!click(&mut tracker, 2, [12.0, 11.0], 4_000));
    assert!(!click(&mut tracker, 2, [112.0, 11.0], 5_000));
    assert!(!click(&mut tracker, 2, [112.0, 11.0], 5_010 + crate::DEFAULT_DOUBLE_CLICK_NS + 1));
    tracker.clear();
    assert!(!click(&mut tracker, 2, [112.0, 11.0], 5_020 + crate::DEFAULT_DOUBLE_CLICK_NS + 2));
}

#[test]
fn strip_layout_bars_and_click_button_emit_expected_geometry_and_hits() {
    use crate::{
        DefaultButtonClass, DefaultClass, DefaultSurfaceClass, DefaultTabBarClass, DefaultTheme,
        DocumentTabBar, MenuBar, PaintCtx, PillStrip, SheetColumn, SubtreeBuilder, SurfaceCatalog,
        SurfaceTone, TooltipCatalog,
    };

    let theme = DefaultTheme::dark();
    assert_eq!(crate::strip_natural_width(5.0, 2.0, 100.0, [40.0, 50.0]), 102.0);
    let mut out: SubtreeBuilder<usize, ()> = SubtreeBuilder::new([400.0, 48.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    {
        let mut ctx = PaintCtx::from_builder(&mut out);
        MenuBar {
            class: DefaultButtonClass::Ghost,
            rect: Rect::new(0.0, 0.0, 200.0, 36.0),
            compact: false,
            compact_icon: "menu",
            compact_icon_size: 16.0,
            compact_inset: 8.0,
            compact_min_size: 12.0,
            pad: 5.0,
            gap: 2.0,
            min_item_width: 16.0,
            labels: &["File", "Edit"],
            raw_widths: &[50.0, 50.0],
            emit_hits: true,
        }
        .paint(&mut ctx, &theme, || 99, |i| i);
        assert_eq!(ctx.out.hits.iter().count(), 2);
        PillStrip {
            class: DefaultButtonClass::Pill,
            rect: Rect::new(0.0, 0.0, 200.0, 36.0),
            pad: 4.0,
            gap: 4.0,
            vertical_inset: 6.0,
            min_pill_height: 16.0,
            min_item_width: 16.0,
            min_avail_width: 24.0,
            text_pad_x: 4.0,
            min_text_width: 8.0,
            count: 2,
            active_idx: Some(1),
            emit_hits: true,
        }
        .paint(&mut ctx, &theme, |_| 60.0, |i| if i == 0 { "A" } else { "B" }, |i| 10 + i);
        DocumentTabBar {
            class: DefaultTabBarClass::Document,
            rect: Rect::new(0.0, 0.0, 180.0, 36.0),
            title: "Doc",
            tab_count: 3,
            pad_x: 12.0,
            emit_hits: true,
        }
        .paint(&mut ctx, &theme, |i| 20 + i);
    }
    assert_eq!(out.hits.iter().count(), 7);
    let event = |phase| PointerEvent::mouse(MouseButton::Primary, phase, [4.0, 4.0], [100.0, 100.0], 0);
    let down = crate::click_button_pointer(&event(PointerPhase::Down).delivered(false, None, 0, None), || 7u32);
    assert_eq!(down.capture, crate::dispatch::CaptureAction::Request);
    assert!(down.intents_vec().is_empty());
    let up_in = crate::click_button_pointer(&event(PointerPhase::Up).delivered(true, None, 1, None), || 7u32);
    assert_eq!(up_in.intents_vec(), vec![7]);
    let up_out = crate::click_button_pointer(&event(PointerPhase::Up), || 7u32);
    assert!(up_out.intents_vec().is_empty());
    let pressed = crate::click_button_pointer(&event(PointerPhase::Down).delivered(true, None, 0, None), || 7u32);
    assert_eq!((pressed.intents_vec(), pressed.capture), (vec![7], crate::dispatch::CaptureAction::Request));

    let mut drag = Some(crate::DirectDrag::start(1u32, [10.0, 20.0], [10.0, 20.0], None, 0, 0));
    assert_eq!(drag.as_mut().unwrap().move_free([25.0, 40.0], 8_000_000, 8_000_000), [25.0, 40.0]);
    assert_eq!(drag.as_ref().unwrap().delta(), [15.0, 20.0]);
    drag.as_mut().unwrap().release_free_at([25.0, 40.0], 16_000_000, 16_000_000, 5);
    assert!(!crate::DirectDrag::reconcile_slot(&mut drag, 16_000_000, 4));
    assert!(crate::DirectDrag::reconcile_slot(&mut drag, 16_000_000, 5));
    assert_eq!(
        crate::resize_rect_by_edges(Rect::new(100.0, 100.0, 200.0, 150.0), [30.0, -20.0], [120.0, 80.0], [true, false, true, false]),
        Rect::new(130.0, 80.0, 170.0, 170.0)
    );
    let sr = crate::connected_radii(12.0, [true, false, false, true]);
    assert_eq!(sr.0, [0.0, 12.0, 12.0, 0.0]);
    let mut sheet: SubtreeBuilder<usize, ()> = SubtreeBuilder::new([400.0, 400.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let mut bodies = 0usize;
    {
        let mut ctx = PaintCtx::from_builder(&mut sheet);
        let surf = theme.surface_style(DefaultSurfaceClass::Sheet, SurfaceTone::Glass);
        let clip = ctx.sheet_surface(
            Rect::new(20.0, 40.0, 200.0, 160.0),
            Some(Rect::new(0.0, 40.0, 20.0, 40.0)),
            sr,
            surf,
            ctk_scene::GlassMode::CanvasBlur,
        );
        ctx.with_clip_id(Some(clip), |ctx| {
            SheetColumn {
                class: DefaultTabBarClass::Equal,
                bounds: Rect::new(20.0, 48.0, 180.0, 140.0),
                pad: 8.0,
                title_gap: 24.0,
                bottom_gap: 2.0,
                count: 2,
            }
            .paint(ctx, &theme, |i| if i == 0 { "One" } else { "Two" }, |_, _, _| { bodies += 1; });
        });
    }
    assert_eq!(sheet.base_rect, Rect::new(0.0, 40.0, 220.0, 160.0));
    assert_eq!(sheet.list.commands.iter().filter(|c| matches!(c, DrawCmd::GlassPanel { mode: ctk_scene::GlassMode::CanvasBlur, .. })).count(), 2);
    assert_eq!(bodies, 2);

    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect: Rect::new(10.0, 10.0, 80.0, 24.0), node_id: accesskit::NodeId(2),
        builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(10.0, 10.0, 80.0, 24.0), true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let mut tooltip_calls = 0usize;
    let hover = shell.dispatch_hover::<ToyComponent, ToyMsg>(
        &mut comps,
        &hits,
        false,
        Some([20.0, 20.0]),
        Some(PointerSource::Mouse { button: MouseButton::Primary }),
        crate::KeyModifiers::default(),
        &[],
        1,
        10,
        &tip_style,
        |_| {
            tooltip_calls += 1;
            Some("Tip".into())
        },
    );
    assert!(!hover.popup_changed && shell.popups.tooltip().is_none());
    assert_eq!(tooltip_calls, 1);
    for step in 1..=50u64 {
        let steady = shell.dispatch_hover::<ToyComponent, ToyMsg>(
            &mut comps,
            &hits,
            false,
            Some([20.0 + (step % 5) as f32, 20.0]),
            Some(PointerSource::Mouse { button: MouseButton::Primary }),
            crate::KeyModifiers::default(),
            &[],
            1,
            10 + step,
            &tip_style,
            |_| {
                tooltip_calls += 1;
                Some("Tip".into())
            },
        );
        assert!(!steady.popup_changed && !steady.needs_rebuild);
    }
    assert_eq!(tooltip_calls, 1);
    let _locale_changed = shell.dispatch_hover::<ToyComponent, ToyMsg>(
        &mut comps,
        &hits,
        false,
        Some([20.0, 20.0]),
        Some(PointerSource::Mouse { button: MouseButton::Primary }),
        crate::KeyModifiers::default(),
        &[],
        2,
        100,
        &tip_style,
        |_| {
            tooltip_calls += 1;
            Some("Tip".into())
        },
    );
    assert_eq!(tooltip_calls, 2);
    assert_eq!(shell.next_timer_ns(&comps), Some(10 + TOOLTIP_DELAY_NS));
    let timer_out = crate::dispatch_timers(
        &mut comps,
        &mut shell,
        10 + TOOLTIP_DELAY_NS,
        &tip_style,
        |_| ToyCtx {
            button_radius: 1,
            slider_radius: 1,
            slider: crate::Presence::Hidden,
            label: "Go",
            button_offset: [0.0; 2],
            root_a11y: accesskit::NodeId(1),
            routed_events: 0,
        },
    );
    assert!(timer_out.general.popup_changed);
    assert!(shell.popups.tooltip().is_some());
    let down = { let __ev = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], [400.0, 300.0], 20); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ToyCtx { button_radius: 1, slider_radius: 1, slider: crate::Presence::Hidden, label: "Go", button_offset: [0.0; 2], root_a11y: accesskit::NodeId(1), routed_events: 0 }) };
    assert_eq!(down.intents_vec(), vec![ToyMsg::Pressed(7)]);
    assert!(shell.popups.tooltip().is_none());
}

#[test]
fn retained_overlays_paint_and_hit_above_later_siblings() {
    struct Surface(u8);
    impl crate::Component for Surface {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { self.0 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            let panel = if self.0 == 1 { Rect::new(0.,0.,80.,40.) } else { Rect::new(40.,0.,40.,40.) };
            out.declare(panel).fill(ctk_scene::Color::rgba(0., 0., 0., 1.)).hit(self.0).finish();
            if self.0 == 1 {
                let body = out.begin_hit_children(&1);
                out.with_clip(Rect::new(0., 0., 5., 5.), Radii::ZERO, |out| {
                    let scope = out.begin_overlay();
                    out.declare(Rect::new(20., 0., 20., 40.)).fill(ctk_scene::Color::WHITE).hit(3).finish();
                    let inside = out.begin_hit_children(&3);
                    out.hit_raw(Rect::new(21., 0., 5., 40.), None, 5);
                    out.end_hit_children(inside);
                    out.end_overlay(scope);
                });
                out.hit_raw(Rect::new(4., 4., 12., 12.), None, 6);
                let inner = out.begin_hit_children(&6);
                let scope = out.begin_overlay();
                out.hit_raw(Rect::new(32., 20., 2., 2.), None, 8);
                out.end_overlay(scope);
                out.hit_raw(Rect::new(7., 7., 3., 3.), None, 7);
                out.end_hit_children(inner);
                out.end_hit_children(body);
            }
        }
    }
    let mut components = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(Surface(1));
    components.push(Surface(2));
    for _ in 0..2 {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [80., 40.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [80., 40.], 1., &mut assembly.splice_target());
        assert!(matches!(assembly.list.commands.last(), Some(ctk_scene::DrawCmd::QuadSdf { rect, clip: None, .. })
            if *rect == Rect::new(20., 0., 20., 40.)));
        let hit = |point| assembly.hits.hit_test_owned(point).map(|(_, owner, target, _)| (owner, *target));
        assert_eq!(hit([30., 20.]), Some((1, 3)));
        assert_eq!(hit([70., 20.]), Some((2, 2)));
        let path = |point| assembly.hits.hit_path(point, &[]).map(|(r,_)| r.target).collect::<Vec<_>>();
        assert_eq!(path([22.,20.]), [5,3]);
        assert_eq!(path([32.,21.]), [8]);
        assert_eq!(path([8.,8.]), [7,6,1]);
    }
}

#[test]
fn hover_rebuilds_only_component_that_reads_interaction_and_ignores_empty_space() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum HoverKey { Left, Right }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct HoverTarget(u8);
    struct HoverComp { key: HoverKey, rect: Rect, target: HoverTarget, builds: usize }
    impl crate::Component for HoverComp {
        type Key = HoverKey;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = HoverTarget;
        type Msg = ();
        fn key(&self) -> HoverKey { self.key }

        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, HoverTarget, HoverKey>) {
            self.builds += 1;
            let state = out.interaction_for_owned(&self.key, &self.target, None);
            let fill = if state.contains(crate::Interaction::HOVER) {
                ctk_scene::Color::WHITE
            } else {
                ctk_scene::Color([0.2; 4])
            };
            out.declare(self.rect).fill(fill).hit(self.target).finish();
        }
    }
    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(HoverComp { key: HoverKey::Left, rect: Rect::new(0.0, 0.0, 40.0, 40.0), target: HoverTarget(1), builds: 0 });
    comps.push(HoverComp { key: HoverKey::Right, rect: Rect::new(60.0, 0.0, 40.0, 40.0), target: HoverTarget(2), builds: 0 });
    let build = |c: &mut crate::Components<HoverComp>| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut splice = assembly.splice_target();
        c.build_scene(&(), [200.0, 100.0], 1.0, &mut splice);
        assembly.hits
    };
    let hits = build(&mut comps);
    assert_eq!((comps.get(&HoverKey::Left).unwrap().builds, comps.get(&HoverKey::Right).unwrap().builds), (1, 1));

    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Move, [150.0, 50.0], [200.0, 100.0], 1));
    let _ = build(&mut comps);
    assert_eq!((comps.get(&HoverKey::Left).unwrap().builds, comps.get(&HoverKey::Right).unwrap().builds), (1, 1));

    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Move, [20.0, 20.0], [200.0, 100.0], 2));
    let _ = build(&mut comps);
    assert_eq!((comps.get(&HoverKey::Left).unwrap().builds, comps.get(&HoverKey::Right).unwrap().builds), (2, 1));

    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Move, [22.0, 22.0], [200.0, 100.0], 3));
    let _ = build(&mut comps);
    assert_eq!((comps.get(&HoverKey::Left).unwrap().builds, comps.get(&HoverKey::Right).unwrap().builds), (2, 1));
}

#[test]
fn retained_components_that_painted_an_async_result_rebuild_when_that_result_arrives() {
    use ctk_scene::Color;
    struct Previews { results: crate::AsyncResults<u8, Color>, revision: u64, parent_revision: u64 }
    struct Tile { key: u8, builds: usize }
    impl crate::Component for Tile {
        type Key = u8;
        type BuildCtx<'a> = Previews;
        type EventCtx<'a> = ();
        type Target = u8;
        type Msg = ();
        fn key(&self) -> u8 { self.key }
        fn build(&mut self, inputs: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            self.builds += 1;
            let _ = inputs.read(|ctx| ctx.revision);
            inputs.publish((out, self.key), |ctx, (out, key)| {
                let fill = ctx.results.get(&key).copied().unwrap_or(Color([0.2; 4]));
                out.declare(Rect::new(f32::from(key) * 10.0, 0.0, 10.0, 10.0)).fill(fill).finish();
            });
        }
    }
    struct Parent { child: crate::Components<Tile>, builds: usize }
    impl crate::Component for Parent {
        type Key = u8;
        type BuildCtx<'a> = Previews;
        type EventCtx<'a> = ();
        type Target = u8;
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn build(&mut self, inputs: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            self.builds += 1;
            let _ = inputs.read(|ctx| ctx.parent_revision);
            let child = &mut self.child;
            inputs.publish((out, child), |ctx, (out, child)| {
                let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [100.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                child.build_scene(ctx, [100.0, 100.0], 1.0, &mut assembly.splice_target());
                for cmd in &assembly.list.commands {
                    if let ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } = cmd { out.declare(*rect).fill(Color(*fill)).finish(); }
                }
            });
        }
    }
    let white = |list: &ctk_scene::DisplayList, x: f32| list.commands.iter().any(|cmd|
        matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } if rect.x == x && *fill == Color::WHITE.0));
    let build = |comps: &mut crate::Components<Parent>, previews: &Previews, rebuild: bool| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [100.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(previews, ([100.0, 100.0], 1.0), 0, &mut assembly.splice_target(), |_| rebuild, |_, _, _| {});
        assembly.list
    };
    let builds = |comps: &crate::Components<Parent>| {
        let parent = comps.get(&0).unwrap();
        (parent.builds, parent.child.get(&1).unwrap().builds, parent.child.get(&2).unwrap().builds)
    };
    let mut child = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    child.push(Tile { key: 1, builds: 0 });
    child.push(Tile { key: 2, builds: 0 });
    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(Parent { child, builds: 0 });
    let mut previews = Previews { results: crate::AsyncResults::default(), revision: 0, parent_revision: 0 };
    let _ = crate::async_results::take_invalidation();
    let _ = build(&mut comps, &previews, true);
    let _ = build(&mut comps, &previews, true);
    assert_eq!(builds(&comps), (1, 1, 1), "nothing changed: every subtree is reused");

    previews.parent_revision = 1;
    let _ = build(&mut comps, &previews, true);
    assert_eq!(builds(&comps), (2, 1, 1), "only the parent rebuilds; both children hit their caches");
    assert!(!crate::async_results::take_invalidation());

    previews.results.insert(9, Color::WHITE);
    assert!(!crate::async_results::take_invalidation(), "a result nobody painted asks for no frame");
    let _ = build(&mut comps, &previews, true);
    assert_eq!(builds(&comps), (2, 1, 1), "a key nobody read rebuilds nothing");

    previews.results.insert(1, Color::WHITE);
    assert!(crate::async_results::take_invalidation(), "an arriving result that was painted asks for a frame without a returned flag");
    let list = build(&mut comps, &previews, false);
    assert!(white(&list, 10.0), "the child read survives the parent-only rebuild and its cache hit, even on the retained shortcut");
    assert_eq!(builds(&comps), (3, 2, 1), "only the child that read key 1 rebuilds");

    previews.results.remove(&1);
    assert!(crate::async_results::take_invalidation());
    assert!(!white(&build(&mut comps, &previews, true), 10.0), "an evicted result unpaints");

    previews.results = crate::AsyncResults::default();
    assert!(crate::async_results::take_invalidation(), "dropping a store invalidates its readers");
    previews.results.insert(2, Color::WHITE);
    let list = build(&mut comps, &previews, true);
    assert!(white(&list, 20.0), "readers rebind to the replacement store");
    assert_eq!(builds(&comps).2, 2);
}

#[test]
fn a_captured_pointer_resting_where_its_owner_asks_for_a_tick_is_redelivered_until_it_moves_away_or_lets_go() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Key { Edge, Header, Popups }
    struct Edge { moves: Vec<([f32; 2], u64)> }
    impl crate::Component for Edge {
        type Key = Key;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> Key { Key::Edge }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, Key>) {
            out.hit(Rect::new(0.0, 0.0, 200.0, 100.0), 1);
        }
        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, Key>>, _: Rect,
            input: crate::ComponentInput<'_, Self::Target, Self::Key>,
        ) -> crate::Update<()> {
            let crate::ComponentInput::Pointer(event, _) = input else { return crate::Update::ignored() };
            match event.phase {
                PointerPhase::Down => crate::Update::consumed().with_capture(),
                PointerPhase::Move => {
                    self.moves.push((event.pos, event.now_ns));
                    let update = crate::Update::consumed();
                    if event.pos[1] > 80.0 { update.with_pointer_tick(event.now_ns + 10) } else { update }
                }
                _ => crate::Update::consumed().with_release(),
            }
        }
    }
    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(Edge { moves: Vec::new() });
    let mut shell: crate::WindowShell<u8, u8, u8, Key> = crate::WindowShell::new(Key::Header, Key::Popups, [0, 0, 0], ctk_scene::CornerCurve::SQUIRCLE);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), [200.0, 100.0], 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut send = |comps: &mut crate::Components<Edge>, phase, pos, now| {
        let event = PointerEvent::mouse(crate::MouseButton::Primary, phase, pos, [200.0, 100.0], now);
        let _ = crate::dispatch_pointer_event(comps, hits.resolve_press(event.pos, &[], Some(event.source)), &mut shell, event, |_, _| ());
    };
    send(&mut comps, PointerPhase::Down, [20.0, 20.0], 1);
    send(&mut comps, PointerPhase::Move, [20.0, 90.0], 2);
    assert_eq!(comps.next_timer_ns(), Some(12));
    assert!(comps.take_held_pointer(11).is_none());
    let held = comps.take_held_pointer(12).expect("the resting pointer comes back at its tick");
    assert_eq!((held.phase, held.pos, held.now_ns), (PointerPhase::Move, [20.0, 90.0], 12));
    send(&mut comps, held.phase, held.pos, held.now_ns);
    assert_eq!(comps.next_timer_ns(), Some(22), "each delivery may ask for the next tick");
    send(&mut comps, PointerPhase::Move, [20.0, 50.0], 15);
    assert_eq!(comps.next_timer_ns(), None, "moving out of the edge drops the tick");
    send(&mut comps, PointerPhase::Move, [20.0, 95.0], 16);
    send(&mut comps, PointerPhase::Up, [20.0, 95.0], 17);
    assert!(comps.take_held_pointer(u64::MAX).is_none(), "a released pointer is never redelivered");
    let moves = &comps.get(&Key::Edge).unwrap().moves;
    assert_eq!(moves.iter().map(|(_, now)| *now).collect::<Vec<_>>(), [2, 12, 15, 16]);
}

#[test]
fn pointer_press_rebuilds_only_interactive_component() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum PressKey { Interactive, Static, Header, Popups }
    struct PressComp { key: PressKey, rect: Rect, reads: bool }
    impl crate::Component for PressComp {
        type Key = PressKey;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> PressKey { self.key }

        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, PressKey>) {
            let color = if self.reads {
                let st = out.interaction_for(&1, None);
                if st.contains(crate::Interaction::PRESSED) {
                    ctk_scene::Color::WHITE
                } else {
                    ctk_scene::Color([0.3; 4])
                }
            } else {
                ctk_scene::Color([0.2; 4])
            };
            out.declare(self.rect).fill(color).finish();
            out.hit(self.rect, 1);
        }
        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, PressKey>>, _: Rect,
            input: crate::ComponentInput<'_, Self::Target, Self::Key>,
        ) -> crate::Update<()> {
            match input {
                crate::ComponentInput::Pointer(event, _) => match event.phase {
                    PointerPhase::Down => crate::Update::consumed().with_capture(),
                    PointerPhase::Up | PointerPhase::Cancel => crate::Update::consumed().with_release(),
                    _ => crate::Update::consumed(),
                },
                _ => crate::Update::ignored(),
            }
        }
    }

    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(PressComp { key: PressKey::Interactive, rect: Rect::new(0.0, 0.0, 50.0, 50.0), reads: true });
    comps.push(PressComp { key: PressKey::Static, rect: Rect::new(60.0, 0.0, 50.0, 50.0), reads: false });
    let mut shell: crate::WindowShell<u8, u8, u8, PressKey> =
        crate::WindowShell::new(PressKey::Header, PressKey::Popups, [0, 0, 0], ctk_scene::CornerCurve::SQUIRCLE);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    let mut splice = assembly.splice_target();
    comps.build_scene(&(), [200.0, 100.0], 1.0, &mut splice);
    let hits = assembly.hits;

    let down_static = { let __ev = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Down, [80.0, 20.0], [200.0, 100.0], 1); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(!down_static.needs_rebuild);
    let up_static = { let __ev = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Up, [80.0, 20.0], [200.0, 100.0], 2); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(!up_static.needs_rebuild);

    let down_interactive = { let __ev = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], [200.0, 100.0], 3); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(down_interactive.needs_rebuild);
    let up_interactive = { let __ev = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Up, [20.0, 20.0], [200.0, 100.0], 4); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(up_interactive.needs_rebuild);
    let leave = crate::dispatch_leave(&mut comps, &mut shell, [200.0, 100.0], 5, |_| ());
    assert!(leave.needs_rebuild);
    let touch = PointerEvent::touch(1, PointerPhase::Down, [20.0, 20.0], [200.0, 100.0], 6);
    let touch_cancel = touch.with_phase(PointerPhase::Cancel);
    let touch_down = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(touch.pos, &[], Some(touch.source)), &mut shell, touch, |_, _| ());
    assert!(touch_down.needs_rebuild);
    let build_fill = |comps: &mut crate::Components<PressComp>| {
        let mut scene = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), [200.0, 100.0], 1.0, &mut scene.splice_target());
        scene.list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } if rect.x == 0.0 => Some(*fill),
            _ => None,
        }).expect("interactive button fill")
    };
    assert_eq!(build_fill(&mut comps), ctk_scene::Color::WHITE.0);
    let cancel = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(touch_cancel.pos, &[], Some(touch_cancel.source)), &mut shell, touch_cancel, |_, _| ());
    assert!(cancel.needs_rebuild);
    assert_eq!(build_fill(&mut comps), [0.3; 4]);
    let down = PointerEvent::touch(2, PointerPhase::Down, [20.0, 20.0], [200.0, 100.0], 8);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| ());
    assert_eq!(build_fill(&mut comps), ctk_scene::Color::WHITE.0);
    let mut cancelled = crate::WindowOutcome::default();
    crate::cancel_active_capture(&mut comps, &mut shell, 9, &mut cancelled, |_| ());
    assert!(cancelled.needs_rebuild);
    assert_eq!(build_fill(&mut comps), [0.3; 4]);
}

#[test]
fn every_focus_change_schedules_the_frame_that_draws_it() {
    use accesskit::NodeId;
    use std::{cell::Cell, rc::Rc};
    struct Field { shown: Rc<Cell<bool>> }
    impl crate::Component for Field {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.declare(Rect::new(0.0, 0.0, 40.0, 40.0)).fill(ctk_scene::Color::WHITE).finish();
            if self.shown.get() && let Some(mount) = out.mount_id(&1) {
                for node in [30, 31, 32] {
                    out.register_focus(crate::FocusEntry { node: NodeId(node), mount, part_key: node, scope: crate::FocusScopeId::ROOT,
                        takes_text: true, takes_space: false, scroll_reveal: None });
                }
            }
        }
        fn handle(&mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> crate::Update<()> {
            match input {
                crate::ComponentInput::Key(..) => crate::Update::consumed().with_focus(NodeId(32)),
                _ => crate::Update::ignored(),
            }
        }
    }
    let shown = Rc::new(Cell::new(false));
    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(Field { shown: shown.clone() });
    let build = |comps: &mut crate::Components<Field>| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), [200.0, 100.0], 1.0, &mut assembly.splice_target());
    };
    build(&mut comps);
    comps.focus_when_mounted(NodeId(30));
    build(&mut comps);
    assert_eq!(comps.focused_node(), None);
    assert!(!comps.has_active_transitions(), "a focus waiting for its control asks for no frame");
    shown.set(true);
    comps.push(Field { shown: shown.clone() });
    build(&mut comps);
    assert_eq!(comps.focused_node(), Some(NodeId(30)), "the focus lands in the frame that mounts its control");
    assert!(comps.has_active_transitions(), "that frame painted the control unfocused, so one more frame must follow");
    build(&mut comps);
    assert!(!comps.has_active_transitions(), "the next frame draws the focus and settles");
    let mut shell: crate::WindowShell<(), (), u8, u8> = crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut moved = crate::WindowOutcome::default();
    shell.apply_update(&mut comps, crate::Update::<()>::consumed().with_focus(NodeId(31)), &mut moved);
    assert_eq!(comps.focused_node(), Some(NodeId(31)));
    assert!(moved.needs_rebuild, "moving focus to a sibling control of the same owner must redraw both rings");
    let mut stayed = crate::WindowOutcome::default();
    shell.apply_update(&mut comps, crate::Update::<()>::consumed().with_focus(NodeId(31)), &mut stayed);
    assert!(!stayed.needs_rebuild, "focusing the focused control asks for no frame");
    let down = crate::KeyPress { keysym: crate::text_edit::KEYSYM_DOWN, utf8: String::new(), modifiers: Default::default() };
    let routed = comps.route_input(&1, &mut (), None, Rect::ZERO, crate::ComponentInput::Key(&down, crate::KeyPhase::Down(None)));
    assert_eq!(comps.focused_node(), Some(NodeId(32)));
    assert!(routed.rebuild, "a key that moves focus inside its owner must redraw both rings");
}

#[test]
fn accessibility_focus_rebuilds_only_when_interactive_owner_changes() {
    use accesskit::{Action, ActionRequest, Node, NodeId, Role};
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum FocusKey {
        Static,
        Interactive,
    }
    struct FocusComp {
        key: FocusKey,
        node: NodeId,
        uses_interaction: bool,
    }
    impl crate::Component for FocusComp {
        type Key = FocusKey;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> FocusKey { self.key }

        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, FocusKey>) {
            let color = if self.uses_interaction
                && out.interaction_for_node(self.node).contains(crate::Interaction::FOCUS_VISIBLE)
            {
                ctk_scene::Color::WHITE
            } else {
                ctk_scene::Color([0.2; 4])
            };
            out.declare(Rect::new(0.0, 0.0, 40.0, 40.0)).fill(color).finish();
        }
        fn accessibility(&self, _ctx: &(), tree: &mut crate::TreeBuilder<FocusKey>) {
            let mut node = Node::new(Role::Button);
            node.add_action(Action::Focus);
            tree.push_child(NodeId(1), self.node, node);
        }
    }

    let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(FocusComp { key: FocusKey::Static, node: NodeId(20), uses_interaction: false });
    comps.push(FocusComp { key: FocusKey::Interactive, node: NodeId(30), uses_interaction: true });
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    let mut splice = assembly.splice_target();
    comps.build_scene(&(), [200.0, 100.0], 1.0, &mut splice);
    let _ = comps.build_accessibility(
        &(),
        crate::TreeBuilder::new(NodeId(1), NodeId(1)),
        Node::new(Role::Window),
    );
    assert!(!comps.owner_uses_interaction(&FocusKey::Static));
    assert!(comps.owner_uses_interaction(&FocusKey::Interactive));

    let focus = |node: NodeId| ActionRequest {
        action: Action::Focus,
        target_tree: accesskit::TreeId::ROOT,
        target_node: node,
        data: None,
    };

    let r1 = comps.route_accessibility_action(&mut (), &focus(NodeId(20))).unwrap();
    assert!(r1.consumed && !r1.rebuild && r1.last_focus() == Some(NodeId(20)));
    assert_eq!(comps.focused_node(), Some(NodeId(20)));

    let r2 = comps.route_accessibility_action(&mut (), &focus(NodeId(20))).unwrap();
    assert!(r2.consumed && !r2.rebuild && r2.last_focus().is_none());

    let r3 = comps.route_accessibility_action(&mut (), &focus(NodeId(30))).unwrap();
    assert!(r3.consumed && r3.rebuild && r3.last_focus() == Some(NodeId(30)));
    assert_eq!(comps.focused_node(), Some(NodeId(30)));

    let r4 = comps.route_accessibility_action(&mut (), &focus(NodeId(30))).unwrap();
    assert!(r4.consumed && !r4.rebuild && r4.last_focus().is_none());

    let r5 = comps.route_accessibility_action(&mut (), &focus(NodeId(20))).unwrap();
    assert!(r5.consumed && r5.rebuild && r5.last_focus() == Some(NodeId(20)));
    assert!(comps.route_accessibility_action(&mut (), &focus(NodeId(99))).is_none());
    assert_eq!(comps.focused_node(), Some(NodeId(20)), "unknown AT target must not steal live focus");

    let check_frame = |comps: &mut crate::Components<FocusComp>, revision, expected_fill| {
        let mut scene = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), [200.0, 100.0], 1.0, &mut scene.splice_target());
        assert_eq!(comps.revision(&FocusKey::Interactive), Some(revision));
        let actual_fill = scene.list.commands.iter().rev().find_map(|command| match command {
            ctk_scene::DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None,
        });
        assert_eq!(actual_fill, Some(expected_fill));
    };
    check_frame(&mut comps, 1, [0.2; 4]);
    let _ = comps.transition_focus(&mut (), Some(NodeId(30)), crate::FocusModality::Pointer);
    check_frame(&mut comps, 1, [0.2; 4]);
    let _ = comps.route_accessibility_action(&mut (), &focus(NodeId(30))).unwrap();
    check_frame(&mut comps, 2, ctk_scene::Color::WHITE.0);
    check_frame(&mut comps, 2, ctk_scene::Color::WHITE.0);
    let _ = comps.route_accessibility_action(&mut (), &focus(NodeId(20))).unwrap();
    check_frame(&mut comps, 3, [0.2; 4]);

    comps.sync_order(&[FocusKey::Static], |_| panic!("existing static component must be retained"));
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    let mut splice = assembly.splice_target();
    comps.build_scene(&(), [200.0, 100.0], 1.0, &mut splice);
    let _ = comps.build_accessibility(&(), crate::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window));
    assert!(comps.route_accessibility_action(&mut (), &focus(NodeId(30))).is_none());
    let live = comps.route_accessibility_action(&mut (), &focus(NodeId(20))).unwrap();
    assert!(live.consumed && !live.rebuild && live.last_focus().is_none());
    assert_eq!(comps.focused_node(), Some(NodeId(20)), "retired AT target must not steal current focus");
}

#[test]
fn every_change_under_a_still_pointer_resolves_hover_and_cursor_to_a_fresh_hit_test() {
    use crate::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, SurfaceTone, TooltipCatalog};
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect, node_id: accesskit::NodeId(2), builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let tips = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let menu_style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
    let hits_at = |at: Rect, cursor| {
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push_shaped_cursor(at, ShapeKind::Squircle, Radii::ZERO, cursor, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
        hits
    };
    let (over, away) = (hits_at(rect, CursorIcon::Text), hits_at(rect.translate(300.0, 0.0), CursorIcon::Text));
    shell.set_canvas_cursor_hint(CursorIcon::Hidden);
    let still = [20.0, 20.0];
    let mut now = 10;
    let mut frame = |shell: &mut crate::WindowShell<&str, u32, ToyTarget, ToyKey>, comps: &mut crate::Components<ToyComponent>, hits: &crate::OwnedHits<ToyTarget, ToyKey>, mutation: &str| {
        now += 10;
        let sample = shell.retained_hover().map(|(pos, _, _)| pos);
        shell.dispatch_hover::<ToyComponent, ToyMsg>(comps, hits, false, sample, Some(mouse), crate::KeyModifiers::default(), &[], 1, now, &tips, |_| None);
        let fresh = sample.filter(|_| shell.popups.top_menu().is_none()).and_then(|pos| hits.hit_and_cursor(pos, &[], Some(mouse)))
            .map(|(hit, _, cursor)| ((hit.owner, hit.target.clone()), cursor));
        assert_eq!(comps.hovered().cloned(), fresh.clone().map(|(hit, _)| hit), "{mutation}: hover is the presented hit under the still pointer");
        let cursor = if shell.popups.top_menu().is_some() { CursorIcon::Default } else { fresh.map_or(CursorIcon::Hidden, |(_, cursor)| cursor) };
        assert_eq!(shell.desired_cursor(), cursor, "{mutation}: the cursor is the presented hit's, the menu's or the canvas hint");
    };
    shell.remember_hover(Some(still), Some(mouse), crate::KeyModifiers::default());
    frame(&mut shell, &mut comps, &over, "first frame");
    shell.popups.open_menu("Menu", "Menu".into(), vec![], rect, &menu_style, 15);
    frame(&mut shell, &mut comps, &over, "a grabbing menu opens");
    assert!(shell.dismiss_top_popup(&mut comps));
    frame(&mut shell, &mut comps, &over, "the menu closes");
    frame(&mut shell, &mut comps, &away, "the control moves away");
    frame(&mut shell, &mut comps, &over, "the control moves back");
    let mut out = crate::WindowOutcome::<ToyMsg>::default();
    shell.apply_capture_transition(crate::dispatch::CaptureTransition::Started(mouse, crate::dispatch::CaptureCursorPolicy::PressedTarget), Some(CursorIcon::Grabbing), &mut out);
    shell.apply_capture_transition(crate::dispatch::CaptureTransition::Released(mouse), None, &mut out);
    frame(&mut shell, &mut comps, &over, "a capture ends");
    shell.remember_hover(None, Some(mouse), crate::KeyModifiers::default());
    frame(&mut shell, &mut comps, &over, "the pointer leaves the window");
}

#[test]
fn presented_hover_routes_cursor_and_tooltip_from_the_same_hit_tree() {
    use crate::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, SurfaceTone, TooltipCatalog};
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect, node_id: accesskit::NodeId(2), builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let mut presented = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    presented.push_shaped_cursor(rect, ShapeKind::Squircle, Radii::ZERO, CursorIcon::Default, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    let sample = Some([20.0, 20.0]);
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &presented, false, sample, Some(mouse),
        crate::KeyModifiers::default(), &[], 1, 10, &style, |_| Some("A".into()));
    let due = shell.popups.next_timer_ns().unwrap();
    assert!(shell.popups.tick_tooltip(due, &style));
    let id = shell.popups.tooltip().unwrap().id;

    let mut next = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    let moved = rect.translate(5., 0.);
    next.push_shaped_cursor(moved, ShapeKind::Squircle, Radii::ZERO, CursorIcon::Text, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    let unchanged = shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &presented, false, sample, Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 1, &style, |_| panic!("same presented target"));
    assert!(!unchanged.popup_changed && !unchanged.cursor_changed && !unchanged.needs_rebuild);
    assert_eq!(shell.desired_cursor(), CursorIcon::Default);
    assert_eq!(shell.popups.tooltip().unwrap().anchor_rect, rect);
    let rederived = shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, sample, Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 2, &style, |_| panic!("same target content"));
    assert!(rederived.popup_changed && rederived.cursor_changed);
    assert_eq!(shell.desired_cursor(), CursorIcon::Text);
    assert_eq!(shell.popups.tooltip().map(|tip| (tip.id, tip.anchor_rect)), Some((id, moved)));
    assert_eq!(comps.hovered().cloned(), Some((ToyKey::Button, ToyTarget::ButtonHit(7))));
    shell.set_capture_cursor(Some(CursorIcon::Grabbing));
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, true, sample, Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 3, &style, |_| None);
    assert_eq!(shell.desired_cursor(), CursorIcon::Grabbing);
    assert!(shell.popups.tooltip().is_none());
    shell.set_capture_cursor(None);

    let menu_style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
    shell.set_canvas_cursor_hint(CursorIcon::Hidden);
    shell.popups.open_menu("Menu", "Menu".into(), vec![], rect, &menu_style, due + 4);
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, Some([150.0, 80.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 4, &style, |_| None);
    assert_eq!(shell.desired_cursor(), CursorIcon::Default, "a grabbing menu shows the arrow over the canvas, as GTK does");
    assert!(shell.dismiss_top_popup(&mut comps));
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, Some([150.0, 80.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 4, &style, |_| None);
    assert_eq!(shell.desired_cursor(), CursorIcon::Hidden, "the frame after the menu closes resolves the canvas cursor under the still pointer");
    shell.popups.open_menu("Menu", "Menu".into(), vec![], rect, &menu_style, due + 4);
    shell.popup_pointer_motion([5.0, 5.0], &style, due + 4);
    shell.popups.close_menu();
    assert!(shell.retained_hover().is_none(), "popup-local motion is never main-window hover");
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, sample,
        Some(PointerSource::Touch { id: 1 }), crate::KeyModifiers::default(), &[], 1, due + 5, &style, |_| None);
    assert!(shell.retained_hover().is_none(), "touch does not produce a hover sample");

    let mut item = crate::PopupItemSpec::command("Dry media", Some(1u32));
    item.tooltip = Some(crate::TooltipContent::titled("Dry media", "Graphite simulation."));
    shell.popups.set_viewport(Rect::new(0.0, 0.0, 800.0, 600.0));
    shell.popups.open_menu("Type", "Type".into(), vec![vec![item]], rect, &menu_style, due + 10);
    let pane = shell.popups.root_menu().unwrap().placed_rect(Rect::new(0.0, 0.0, 800.0, 600.0));
    let row = shell.popups.root_menu().unwrap().items[0].rect;
    let pt = [pane.x + row.x + row.width * 0.5, pane.y + row.y + row.height * 0.5];
    shell.popup_pointer_motion(pt, &style, due + 20);
    assert!(shell.popups.tick_tooltip(due + 20 + crate::TOOLTIP_DELAY_NS, &style));
    assert!(shell.popups.tooltip().is_some());
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, None, None,
        crate::KeyModifiers::default(), &[], 1, due + 20 + crate::TOOLTIP_DELAY_NS + 1, &style, |_| None);
    assert!(shell.popups.tooltip().is_some(), "presented hover without a main-window pointer keeps the menu tooltip");
    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &next, false, Some([300.0, 300.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 1, due + 20 + crate::TOOLTIP_DELAY_NS + 2, &style, |_| None);
    assert!(shell.popups.tooltip().is_none(), "moving onto the main window clears the menu tooltip");
}

#[test]
fn tooltip_reconcile_never_shows_a_tooltip_for_a_gone_target() {
    use crate::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, SurfaceTone, TooltipCatalog};
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect, node_id: accesskit::NodeId(2), builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_shaped_cursor(rect, ShapeKind::Squircle, Radii::ZERO, CursorIcon::Default, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    let empty_hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    let sample = Some([20.0, 20.0]);
    let mk_ctx = || ToyCtx {
        button_radius: 1,
        slider_radius: 1,
        slider: crate::Presence::Hidden,
        label: "Go",
        button_offset: [0.0; 2],
        root_a11y: accesskit::NodeId(1),
        routed_events: 0,
    };

    shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &hits, false, sample, Some(mouse),
        crate::KeyModifiers::default(), &[], 1, 10, &style, |_| Some("Tip".into()));
    let due = shell.popups.next_timer_ns().unwrap();
    assert!(!shell.reconcile_tooltip(&comps, &hits));
    assert_eq!(shell.popups.next_timer_ns(), Some(due));
    assert!(!shell.reconcile_tooltip(&comps, &empty_hits));
    assert!(shell.popups.next_timer_ns().is_none());
    let ticked = crate::dispatch_timers(&mut comps, &mut shell, due, &style, |_| mk_ctx());
    assert!(!ticked.general.popup_changed && shell.popups.tooltip().is_none());

    assert!(shell.open_tooltip(ToyTarget::ButtonHit(7), "Held".into(), rect, &style, due + 1));
    assert!(shell.popups.tooltip().is_some());
    assert!(!shell.reconcile_tooltip(&comps, &hits));
    assert!(shell.reconcile_tooltip(&comps, &empty_hits));
    assert!(shell.popups.tooltip().is_none());

    let mut item = crate::PopupItemSpec::command("Dry media", Some(1u32));
    item.tooltip = Some(crate::TooltipContent::titled("Dry media", "Graphite simulation."));
    let menu_style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
    shell.popups.set_viewport(Rect::new(0.0, 0.0, 800.0, 600.0));
    shell.popups.open_menu("Type", "Type".into(), vec![vec![item]], rect, &menu_style, due + 10);
    let pane = shell.popups.root_menu().unwrap().placed_rect(Rect::new(0.0, 0.0, 800.0, 600.0));
    let row = shell.popups.root_menu().unwrap().items[0].rect;
    shell.popup_pointer_motion([pane.x + row.x + row.width * 0.5, pane.y + row.y + row.height * 0.5], &style, due + 20);
    assert!(shell.popups.tick_tooltip(due + 20 + crate::TOOLTIP_DELAY_NS, &style));
    assert!(!shell.reconcile_tooltip(&comps, &empty_hits));
    assert!(shell.popups.tooltip().is_some());
}

#[test]
fn menu_opener_marks_only_its_node_rebuilds_opener_and_clears_on_close() {
    use crate::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, SurfaceTone, WindowOutcome, close_menu_popup, open_menu_popup};
    struct OpenerRow { rect: Rect, node: accesskit::NodeId, builds: usize, seen: Interaction }
    impl crate::Component for OpenerRow {
        type Key = ToyKey;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ToyTarget;
        type Msg = ToyMsg;
        fn key(&self) -> ToyKey { ToyKey::Button }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, ToyTarget, ToyKey>) {
            self.builds += 1;
            self.seen = out.interaction_for_owned(&ToyKey::Button, &ToyTarget::ButtonHit(7), Some(self.node));
            out.set_base_rect(self.rect, false);
            out.declare(self.rect).fill(ctk_scene::Color([0.2, 0.4, 0.8, 1.0])).hit(ToyTarget::ButtonHit(7)).finish();
        }
    }
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let opener = accesskit::NodeId(2);
    let other = accesskit::NodeId(9);
    let mut comps = crate::Components::<OpenerRow>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(OpenerRow { rect, node: opener, builds: 0, seen: Interaction::NONE });
    let mount = comps.mount_id(&ToyKey::Button).unwrap();
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let menu_style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
    let build = |comps: &mut crate::Components<OpenerRow>| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [300.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), [300.0, 200.0], 1.0, &mut assembly.splice_target());
    };
    build(&mut comps);
    let row = comps.get(&ToyKey::Button).unwrap();
    assert_eq!((row.builds, row.seen.is_menu_open()), (1, false));

    let mut out = WindowOutcome::default();
    assert!(open_menu_popup(&mut comps, &mut shell, "m1", "m1".into(), vec![], rect, &menu_style, 10, Some((mount, Some(opener))), &mut out, |_| ()));
    let snap = comps.interaction_snapshot();
    let st = snap.for_node(opener);
    assert!(st.is_menu_open() && !st.is_pressed() && !st.is_contacted());
    assert!(!snap.for_node(other).is_menu_open());
    build(&mut comps);
    let row = comps.get(&ToyKey::Button).unwrap();
    assert_eq!((row.builds, row.seen.is_menu_open()), (2, true), "opening a menu rebuilds the opener component with MENU_OPEN");

    let mut out2 = WindowOutcome::default();
    assert!(open_menu_popup(&mut comps, &mut shell, "m2", "m2".into(), vec![], rect, &menu_style, 20, Some((mount, Some(other))), &mut out2, |_| ()));
    let snap2 = comps.interaction_snapshot();
    assert!(!snap2.for_node(opener).is_menu_open() && snap2.for_node(other).is_menu_open());
    build(&mut comps);
    let row = comps.get(&ToyKey::Button).unwrap();
    assert_eq!((row.builds, row.seen.is_menu_open()), (3, false), "switching the opener clears MENU_OPEN on the previous row");

    let mut out3 = WindowOutcome::default();
    assert!(close_menu_popup(&mut comps, &mut shell, 30, &mut out3, |_| ()));
    assert!(!comps.interaction_snapshot().for_node(other).is_menu_open());
    build(&mut comps);
    let row = comps.get(&ToyKey::Button).unwrap();
    assert_eq!((row.builds, row.seen.is_menu_open()), (4, false), "closing the menu rebuilds the opener component");
}

#[test]
fn popover_surface_suppresses_background_tooltips_and_keeps_popover_tooltips() {
    use crate::{Component, Components, DefaultClass, DefaultTheme, PaintCtx, SurfaceTone, TooltipCatalog};
    struct PopupComp {
        bg_rect: Rect,
        opener_rect: Rect,
        pop_rect: Rect,
        preset: Option<ctk_scene::SurfacePreset>,
    }
    impl Component for PopupComp {
        type Key = ToyKey;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ToyTarget;
        type Msg = ToyMsg;
        fn key(&self) -> ToyKey { ToyKey::Button }
        fn can_reuse(&self) -> bool { false }
        fn build(&mut self, _inputs: &mut crate::BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, ToyTarget, ToyKey>) {
            const OPENER: ctk_scene::SteerKey = ctk_scene::SteerKey::hashed(1, b"opener");
            paint.hit(self.bg_rect, ToyTarget::ButtonHit(7));
            paint.with_steer(Some(ctk_scene::SteerTarget::keep(OPENER)), |paint| paint.hit(self.opener_rect, ToyTarget::ButtonHit(9)));
            if let Some(preset) = self.preset {
                let entry = ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::popover(42), preset).with_steered_by(ctk_scene::SteerKeys::one(OPENER));
                paint.in_popup(entry, |paint| { paint.hit(self.pop_rect, ToyTarget::ButtonHit(8)); });
            }
        }
    }
    let build = |comps: &mut Components<PopupComp>| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [400.0, 300.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), [400.0, 300.0], 1.0, &mut target);
        assembly.finalize([400.0, 300.0], 0, true, 0, &mut crate::PodDamageTracker::default(), &mut crate::CompositorMotionState::default()).1
    };

    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let bg_rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let pop_rect = Rect::new(10.0, 44.0, 160.0, 40.0);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    let opener_rect = Rect::new(110.0, 10.0, 80.0, 24.0);
    comps.push(PopupComp { bg_rect, opener_rect, pop_rect, preset: None });
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);

    let closed = build(&mut comps);
    assert!(shell.open_tooltip(ToyTarget::ButtonHit(9), "Opener".into(), opener_rect, &style, 10));
    assert!(!shell.reconcile_tooltip(&comps, &closed), "an opener keeps its tooltip while its popover is closed");
    comps.get_mut(&ToyKey::Button).unwrap().preset = Some(ctk_scene::SurfacePreset::POPUP_PASS_THROUGH);
    let pass_through = build(&mut comps);
    assert!(shell.reconcile_tooltip(&comps, &pass_through) && shell.popups.tooltip().is_none(), "opening a popover closes its opener's tooltip");
    let _ = shell.dispatch_hover::<PopupComp, ToyMsg>(&mut comps, &pass_through, false, Some([120.0, 20.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 0, 5, &style, |_| Some("Opener".into()));
    assert!(!shell.popups.tick_tooltip(5 + crate::TOOLTIP_DELAY_NS + 1, &style), "an opener shows no tooltip while its popover is open");
    assert!(shell.open_tooltip(ToyTarget::ButtonHit(7), "Background".into(), bg_rect, &style, 10));
    assert!(!shell.reconcile_tooltip(&comps, &pass_through), "a non-modal popover keeps tooltips outside it");
    assert!(shell.popups.tooltip().is_some());
    let _ = shell.dispatch_hover::<PopupComp, ToyMsg>(&mut comps, &pass_through, false, Some([20.0, 20.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 1, 20, &style, |_| Some("Background".into()));
    assert!(shell.popups.tooltip().is_some(), "hovering beside a non-modal popover keeps tooltips working");

    comps.get_mut(&ToyKey::Button).unwrap().preset = Some(ctk_scene::SurfacePreset::POPUP_MODAL);
    let modal = build(&mut comps);
    assert!(shell.reconcile_tooltip(&comps, &modal), "opening a modal popover closes any tooltip behind it");
    assert!(shell.popups.tooltip().is_none());

    let _ = shell.dispatch_hover::<PopupComp, ToyMsg>(&mut comps, &modal, false, Some([20.0, 20.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 2, 30, &style, |_| Some("Background".into()));
    assert!(!shell.popups.tick_tooltip(30 + crate::TOOLTIP_DELAY_NS + 1, &style));
    assert!(shell.popups.tooltip().is_none(), "hovering behind a modal popover never opens a tooltip");

    let _ = shell.dispatch_hover::<PopupComp, ToyMsg>(&mut comps, &modal, false, Some([20.0, 60.0]), Some(mouse),
        crate::KeyModifiers::default(), &[], 2, 1_000_000_000, &style, |_| Some("Cut Set Name".into()));
    assert!(shell.popups.tick_tooltip(1_000_000_000 + crate::TOOLTIP_DELAY_NS + 1, &style));
    assert!(shell.popups.tooltip().is_some(), "hovering a cut row inside the modal popover still shows its tooltip");
}

#[test]
fn a_held_press_keeps_its_parts_cursor_when_a_presented_frame_rederives_hover() {
    use crate::{DefaultClass, DefaultTheme, SurfaceTone, TooltipCatalog};
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect, node_id: accesskit::NodeId(2), builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_shaped_cursor(rect, ShapeKind::Squircle, Radii::ZERO, CursorIcon::Pointer, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    shell.set_canvas_cursor_hint(CursorIcon::Hidden);
    let mut hover = |shell: &mut crate::WindowShell<&str, u32, ToyTarget, ToyKey>, held: bool, pos: [f32; 2], now: u64| {
        shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &hits, held, Some(pos), Some(mouse),
            crate::KeyModifiers::default(), &[], 1, now, &style, |_| None);
        shell.desired_cursor()
    };
    assert_eq!(hover(&mut shell, false, [20.0, 20.0], 10), CursorIcon::Pointer);
    assert_eq!(hover(&mut shell, true, [20.0, 20.0], 20), CursorIcon::Pointer, "a presented frame during the press keeps the pressed part's cursor");
    assert_eq!(hover(&mut shell, true, [150.0, 80.0], 30), CursorIcon::Pointer, "the press owns the cursor until it ends");
    assert_eq!(hover(&mut shell, false, [150.0, 80.0], 40), CursorIcon::Hidden, "after the press, hover resolves the canvas cursor again");
}

#[test]
fn each_pointer_device_keeps_its_own_cursor_decision() {
    use crate::{CursorDevice, DefaultClass, DefaultTheme, Interaction, MenuCatalog, SurfaceTone, TooltipCatalog};
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 10.0, 80.0, 24.0);
    let mut comps = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ToyComponent::Button(ToyButton {
        tx: TransformId::ROOT, rect, node_id: accesskit::NodeId(2), builds: 0, a11y_calls: 0, pointer_calls: 0,
    }));
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_shaped_cursor(rect, ShapeKind::Squircle, Radii::ZERO, CursorIcon::Text, true, None, ToyKey::Button, ToyTarget::ButtonHit(7));
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let (mouse, pen) = (PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 3 });
    let (on_chrome, on_canvas) = ([20.0, 20.0], [300.0, 300.0]);
    shell.set_canvas_cursor_hint(CursorIcon::Hidden);
    let mut hover = |shell: &mut crate::WindowShell<&str, u32, ToyTarget, ToyKey>, pos: Option<[f32; 2]>, source| {
        let _ = shell.dispatch_hover::<ToyComponent, ToyMsg>(&mut comps, &hits, false, pos, Some(source),
            crate::KeyModifiers::default(), &[], 1, 10, &style, |_| None);
        let decision = shell.cursor_decision();
        [decision.for_device(CursorDevice::Pointer), decision.for_device(CursorDevice::Pen(3)), decision.active()]
    };
    use CursorIcon::{Default, Grab, Hidden, Text};
    assert_eq!(hover(&mut shell, Some(on_chrome), mouse), [Text, Hidden, Text], "mouse over chrome, pen not seen yet");
    assert_eq!(hover(&mut shell, Some(on_canvas), pen), [Text, Hidden, Hidden], "the pen draws on the canvas while the mouse rests on chrome");
    shell.set_canvas_cursor_hint(Grab);
    assert_eq!(hover(&mut shell, Some(on_canvas), pen), [Text, Grab, Grab], "a tool change reaches the device over the canvas only");
    assert_eq!(hover(&mut shell, Some(on_chrome), pen), [Text, Text, Text], "the pen moves onto chrome");
    assert_eq!(hover(&mut shell, Some(on_canvas), mouse), [Grab, Text, Grab], "the mouse moves onto the canvas; the pen keeps chrome");
    assert_eq!(hover(&mut shell, None, pen), [Grab, Grab, Grab], "pen proximity out forgets its chrome cursor");
    let menu_style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
    shell.popups.open_menu("Menu", "Menu".into(), vec![], rect, &menu_style, 20);
    assert_eq!(hover(&mut shell, Some(on_canvas), mouse), [Default, Default, Default], "a grabbing menu owns every device outside it");
}

#[test]
fn dispatcher_long_press_unmount_cancel_and_modal_takeover_drain_effects() {
    use crate::{
        Component, ComponentInput, Components, DefaultClass, DefaultTheme, KeyModifiers,
        LONG_PRESS_NS, MenuCatalog, SecondaryClickEvent, SurfaceTone,
        TooltipCatalog, WindowOutcome, WindowShell,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Key {
        A,
        B,
        Header,
        Popups,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct Part(u8);
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg {
        Cancelled(PointerSource),
        LongPressed(PointerSource, u8),
        Secondary(PointerSource, u8, bool),
    }

    struct CaptureComp {
        key: Key,
        scroll: ScrollAreaKey,
        events: Vec<String>,
    }

    impl Component for CaptureComp {
        type Key = Key;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = Part;
        type Msg = Msg;

        fn key(&self) -> Key {
            self.key
        }

        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, Part, Key>) {}
        fn handle(
            &mut self,
            _: &mut (),
            hit: Option<&RoutedHit<Part, Key>>,
            _: Rect,
            input: ComponentInput<'_, Self::Target, Self::Key>,
        ) -> Update<Msg> {
            match input {
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down => {
                        self.events.push("down".into());
                        Update::consumed().with_capture().with_long_press()
                    }
                    PointerPhase::Move => {
                        self.events.push("move".into());
                        Update::consumed()
                    }
                    PointerPhase::Up => {
                        self.events.push("up".into());
                        Update::consumed().with_release()
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        self.events.push("cancel".into());
                        Update::intent(Msg::Cancelled(ev.source))
                            .with_release()
                            .with_effect(Effect::CancelFling(self.scroll))
                    }
                },
                ComponentInput::LongPress(lp) => {
                    self.events.push("long_press".into());
                    let id = hit.map_or(0, |h| h.target.0);
                    Update::intent(Msg::LongPressed(lp.source, id))
                }
                ComponentInput::SecondaryClick(sc) => {
                    self.events.push("secondary".into());
                    let id = hit.map_or(0, |h| h.target.0);
                    Update::intent(Msg::Secondary(sc.source, id, sc.modifiers.shift))
                }
                _ => Update::ignored(),
            }
        }
    }

    let (area_a, area_b) = (ScrollAreaKey(1), ScrollAreaKey(2));
    let theme = DefaultTheme::dark();
    let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, crate::Interaction::NONE);
    let mut shell: WindowShell<u8, (), Part, Key> =
        WindowShell::new(Key::Header, Key::Popups, [Part(90), Part(91), Part(92)], ctk_scene::CornerCurve::SQUIRCLE);
    let rect_a = Rect::new(10.0, 10.0, 80.0, 40.0);
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_shaped_cursor(
        rect_a,
        ShapeKind::Squircle,
        Radii::ZERO,
        CursorIcon::Grab,
        true,
        None,
        Key::A,
        Part(1),
    );

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(CaptureComp { key: Key::A, scroll: area_a, events: Vec::new() });
    comps.push(CaptureComp { key: Key::B, scroll: area_b, events: Vec::new() });

    let vp = [400.0, 300.0];
    let pen = PointerSource::Pen { tool_id: 7 };
    let _ = { let __ev = PointerEvent::pen(7, PointerPhase::Down, [20.0, 20.0], vp, 100_000_100).with_device_ns(100); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(shell.desired_cursor(), CursorIcon::Grab);
    assert_eq!(shell.next_timer_ns(&comps), Some(100 + LONG_PRESS_NS));

    let second_finger_up = { let __ev = PointerEvent::touch(99, PointerPhase::Up, [20.0, 20.0], vp, 200); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(!second_finger_up.consumed);
    assert_eq!(shell.desired_cursor(), CursorIcon::Grab);
    assert!(comps.has_capture());

    let lp_out = crate::dispatch_timers(&mut comps, &mut shell, 100 + LONG_PRESS_NS, &tip_style, |_| ());
    assert_eq!(lp_out.gestures.len(), 1);
    assert_eq!(lp_out.gestures[0].0, pen);
    assert_eq!(lp_out.gestures[0].1.intents_vec(), vec![Msg::Cancelled(pen), Msg::LongPressed(pen, 1)]);
    assert_eq!(lp_out.gestures[0].1.effects_vec(), vec![Effect::CancelFling(area_a)]);
    assert!(!comps.has_capture());
    assert_ne!(shell.desired_cursor(), CursorIcon::Grab);

    let trailing_up = { let __ev = PointerEvent::pen(7, PointerPhase::Up, [20.0, 20.0], vp, 100 + LONG_PRESS_NS + 50); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(trailing_up.consumed);
    assert!(trailing_up.intents_vec().is_empty());

    let _ = { let __ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], vp, 1_000); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(shell.next_timer_ns(&comps), None);
    let _ = { let __ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [20.0, 20.0], vp, 1_000 + LONG_PRESS_NS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };

    let ctk_slop = comps.gesture_policy().slop;
    let touch_base = 100 + LONG_PRESS_NS + 50;
    let _ = { let __ev = PointerEvent::touch(5, PointerPhase::Down, [20.0, 20.0], vp, touch_base); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(shell.next_timer_ns(&comps).is_some());
    let _ = { let __ev = PointerEvent::touch(5, PointerPhase::Move, [21.0 + ctk_slop, 20.0], vp, touch_base + 100); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(shell.next_timer_ns(&comps).is_some());
    let _ = { let __ev = PointerEvent::touch(5, PointerPhase::Move, [rect_a.max_x() + ctk_slop + 1.0, 20.0], vp, touch_base + 150); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(shell.next_timer_ns(&comps), None);
    let mut modal_out = WindowOutcome::default();
    crate::open_menu_popup(
        &mut comps,
        &mut shell,
        1u8,
        "Menu".into(),
        vec![],
        rect_a,
        &menu_style,
        touch_base + 200,
        None,
        &mut modal_out,
        |_| (),
    );
    assert_eq!(modal_out.intents_vec(), vec![Msg::Cancelled(PointerSource::Touch { id: 5 })]);
    assert_eq!(modal_out.effects_vec(), vec![Effect::CancelFling(area_a)]);
    assert!(!comps.has_capture());
    assert!(crate::close_menu_popup(&mut comps, &mut shell, touch_base + 900, &mut WindowOutcome::default(), |_| ()));

    let _ = { let __ev = PointerEvent::touch(6, PointerPhase::Down, [20.0, 20.0], vp, touch_base + 1_000); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(shell.next_timer_ns(&comps).is_some());
    let mut replaced_hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    replaced_hits.push(rect_a, true, None, Key::A, Part(2));
    assert!(comps.reconcile_long_press_target(&replaced_hits));
    assert_eq!(shell.next_timer_ns(&comps), None);

    let (unmount_upd, unmount_tr) = comps.sync_order_with_ctx(&[Key::B], &mut (), touch_base + 1_500, |_| {
        unreachable!()
    });
    assert_eq!(unmount_upd.intents_vec(), vec![Msg::Cancelled(PointerSource::Touch { id: 6 })]);
    assert_eq!(unmount_upd.effects_vec(), vec![Effect::CancelFling(area_a)]);
    assert_eq!(unmount_tr, crate::CaptureTransition::Cancelled(PointerSource::Touch { id: 6 }));
    assert!(!comps.has_capture());

    comps.push(CaptureComp { key: Key::A, scroll: area_a, events: Vec::new() });
    let sec_out = { let __ev = SecondaryClickEvent {
            source: PointerSource::Pen { tool_id: 9 },
            pos: [20.0, 20.0],
            modifiers: KeyModifiers { shift: true, ..KeyModifiers::default() },
            now_ns: 4_000,
        }; let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_secondary_click(&mut comps, __press, &mut shell, __ev, |_| false, |_, _| ()) };
    assert_eq!(
        sec_out.intents_vec(),
        vec![Msg::Secondary(PointerSource::Pen { tool_id: 9 }, 1, true)]
    );
    shell.dispatch_hover::<CaptureComp, Msg>(&mut comps, &hits, false, Some([20.0, 20.0]),
        Some(pen), KeyModifiers::default(), &[], 1, 4_100, &tip_style, |_| None);
    assert_eq!(shell.desired_cursor(), CursorIcon::Grab);
    let _ = { let __ev = PointerEvent::pen(7, PointerPhase::Down, [20.0, 20.0], vp, 4_200); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let cancel = { let __ev = PointerEvent::pen(7, PointerPhase::Cancel, [20.0, 20.0], vp, 4_300); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert!(cancel.cursor_changed);
    assert_eq!(shell.desired_cursor(), CursorIcon::Default);
    assert!(shell.retained_hover().is_none());
    assert!(!comps.has_capture() && comps.hovered().is_none());

}

#[path = "../../../tools/validation/ui_boundary.rs"]
mod ui_boundary;

#[test]
fn ctk_boundary_scan_enforces_clean_toolkit_rules() {
    ui_boundary::scan();
}

#[test]
fn ignored_long_press_preserves_original_capture_through_physical_up() {
    use crate::{
        Component, ComponentInput, Components, DefaultClass, DefaultTheme, LONG_PRESS_NS,
        SurfaceTone, TooltipCatalog, WindowShell,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Key { Control, Header, Popups }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct Part(u8);
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg { Released, Cancelled }

    struct DecliningComp {
        enroll: bool,
    }
    impl Component for DecliningComp {
        type Key = Key;
        type Target = Part;
        type Msg = Msg;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> Key { Key::Control }

        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, Part, Key>) {}
        fn handle(
            &mut self,
            _: &mut (),
            _: Option<&RoutedHit<Part, Key>>,
            _: Rect,
            input: ComponentInput<'_, Self::Target, Self::Key>,
        ) -> Update<Msg> {
            match input {
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down => {
                        let upd = Update::consumed().with_capture();
                        if self.enroll { upd.with_long_press() } else { upd }
                    }
                    PointerPhase::Up => Update::intent(Msg::Released).with_release(),
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        Update::intent(Msg::Cancelled).with_release()
                    }
                    PointerPhase::Move => Update::consumed(),
                },
                ComponentInput::LongPress(_) => Update::ignored(),
                _ => Update::ignored(),
            }
        }
    }

    let theme = DefaultTheme::dark();
    let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let vp = [400.0, 300.0];

    for enroll in [false, true] {
        let mut shell: WindowShell<u8, (), Part, Key> =
            WindowShell::new(Key::Header, Key::Popups, [Part(90), Part(91), Part(92)], ctk_scene::CornerCurve::SQUIRCLE);
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push_shaped_cursor(
            Rect::new(10.0, 10.0, 80.0, 40.0),
            ShapeKind::Squircle,
            Radii::ZERO,
            CursorIcon::Pointer,
            true,
            None,
            Key::Control,
            Part(1),
        );
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DecliningComp { enroll });

        let _ = { let __ev = PointerEvent::pen(5, PointerPhase::Down, [20.0, 20.0], vp, 100); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
        assert!(comps.has_capture());
        assert_eq!(shell.next_timer_ns(&comps), enroll.then_some(100 + LONG_PRESS_NS));

        let tick = crate::dispatch_timers(&mut comps, &mut shell, 100 + LONG_PRESS_NS, &tip_style, |_| ());
        assert!(tick.general.intents_vec().is_empty() && tick.gestures.iter().all(|(_, o)| o.intents_vec().is_empty()));
        assert!(comps.has_capture(), "declining LongPress (enroll={enroll}) must keep capture");
        assert_eq!(shell.next_timer_ns(&comps), None);

        let up = { let __ev = PointerEvent::pen(5, PointerPhase::Up, [20.0, 20.0], vp, 100 + LONG_PRESS_NS + 50); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
        assert_eq!(up.intents_vec(), vec![Msg::Released]);
        assert!(!comps.has_capture());
    }
}

#[test]
fn input_layouts_keep_the_published_contact_origin_across_eviction() {
    let mut frames = crate::retained::InputLayouts::default();
    let down = std::sync::Arc::new("down");
    frames.submit(1, down.clone());
    frames.submit(1, std::sync::Arc::new("duplicate"));
    assert!(std::sync::Arc::ptr_eq(&frames.present(1, 1).unwrap(), &down));
    let press = crate::PressId::alloc(PointerSource::Touch { id: 1 });
    frames.capture_for(press, 1, down.clone());
    frames.submit(2, std::sync::Arc::new("next"));
    assert!(frames.present(3, 3).is_none());
    assert_eq!(frames.presented_seq(), 1);
    assert!(frames.present(2, 2).is_some());
    assert_eq!(frames.submitted_count(), 1);
    assert!(std::sync::Arc::ptr_eq(frames.at(1).unwrap(), &down));
    frames.release();
    assert!(frames.at(1).is_none());
}

#[test]
fn pending_directional_claim_drains_each_contact_before_the_next_tap() {
    use crate::{ClaimProgress, Component, ComponentInput, Components, DirectionalClaim, GestureOffers};

    struct Edge;
    impl Component for Edge {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = usize;

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &usize, _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            (GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::Both)).into()
        }
        fn directional_claim(_: &usize, _: &RoutedHit<u8, u8>, _: Rect, _: &PointerEvent) -> Option<DirectionalClaim<Self>> {
            Some(DirectionalClaim { axes: [true, true], track: Box::new(|_, _, _| ClaimProgress::Pending) })
        }
        fn handle(&mut self, activations: &mut usize, _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                ComponentInput::Pointer(event, _) if event.phase == PointerPhase::Down => Update::consumed().with_capture(),
                ComponentInput::Pointer(event, _) if event.phase == PointerPhase::Up => {
                    *activations += 1;
                    Update::consumed().with_release()
                }
                _ => Update::ignored(),
            }
        }
    }

    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(Edge);
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0., 0., 200., 100.), true, None, 1, 1);
    let mut activations = 0;
    let route = |components: &mut Components<Edge>, activations: &mut usize, id, phase, x, time| {
        let event = PointerEvent::touch(id, phase, [x, 25.], [200., 100.], time);
        let hit = hits.routed_hit_scrolled(event.pos, &[]);
        let _ = components.route_mounted_pointer(activations, &hits, &[], event, hit);
    };

    route(&mut components, &mut activations, 1, PointerPhase::Down, 20., 1_000_000);
    route(&mut components, &mut activations, 1, PointerPhase::Move, 30., 2_000_000);
    route(&mut components, &mut activations, 2, PointerPhase::Down, 40., 3_000_000);
    route(&mut components, &mut activations, 1, PointerPhase::Up, 30., 4_000_000);
    assert!(components.has_capture(), "second contact is still down");
    route(&mut components, &mut activations, 2, PointerPhase::Up, 40., 5_000_000);
    assert!(!components.has_capture());
    assert_eq!(activations, 0);

    route(&mut components, &mut activations, 2, PointerPhase::Down, 40., 6_000_000);
    route(&mut components, &mut activations, 2, PointerPhase::Up, 40., 7_000_000);
    assert_eq!(activations, 1);
    assert!(!components.has_capture());
}

#[test]
fn a_claimed_capture_shows_the_claimed_targets_cursor_for_mouse_and_pen() {
    use crate::{ClaimProgress, Component, ComponentInput, Components, DirectionalClaim, GestureOffers, WindowShell};

    struct Panel;
    impl Component for Panel {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers { GestureOffers::TAP.into() }
        fn directional_claim(_: &(), _: &RoutedHit<u8, u8>, _: Rect, _: &PointerEvent) -> Option<DirectionalClaim<Self>> {
            Some(DirectionalClaim { axes: [true, false], track: Box::new(|_, _, _| ClaimProgress::Accepted((RoutedHit { owner: 1, target: 2 }, Rect::new(196., 0., 8., 100.)))) })
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                ComponentInput::Pointer(event, _) if event.phase == PointerPhase::Down => Update::consumed().with_capture(),
                ComponentInput::Pointer(event, _) if event.phase == PointerPhase::Up => Update::consumed().with_release(),
                _ => Update::consumed(),
            }
        }
    }

    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_shaped_cursor(Rect::new(0., 0., 196., 100.), ShapeKind::Squircle, Radii::ZERO, CursorIcon::Default, true, None, 1, 1);
    hits.push_shaped_cursor(Rect::new(196., 0., 8., 100.), ShapeKind::Squircle, Radii::ZERO, CursorIcon::ColResize, true, None, 1, 2);
    for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 3 }] {
        let mut shell: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Panel);
        for (phase, x, ns) in [(PointerPhase::Down, 20., 1_000_000), (PointerPhase::Move, 60., 20_000_000)] {
            let _ = { let __ev = PointerEvent::from_source(source, phase, [x, 50.], [400., 100.], ns); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut components, __press, &mut shell, __ev, |_, _| ()) };
        }
        assert!(components.has_capture(), "{source:?}");
        assert_eq!(shell.desired_cursor(), CursorIcon::ColResize, "{source:?}");
    }
}

#[test]
fn held_reorder_drag_lifts_after_the_hold_drops_once_and_cancels_without_dropping() {
    use crate::{Component, ComponentInput, Components, Pickup, ReorderDrag, ReorderStep};

    #[derive(Default)]
    struct Tiles { drag: Option<ReorderDrag<u8>>, steps: Vec<ReorderStep>, ghost: Option<Rect> }
    impl Component for Tiles {
        type Key = u8;
        type Target = u8;
        type Msg = ReorderStep;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers { Pickup::Hold.offers().into() }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, rect: Rect, input: ComponentInput<'_, u8, u8>) -> Update<ReorderStep> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            if Pickup::Hold.lifts(event) {
                self.drag = Some(ReorderDrag::pickup(hit.map_or(0, |h| h.target), event, rect));
                return Update::consumed().with_capture();
            }
            let Some(drag) = self.drag.as_mut() else { return Update::ignored() };
            let update = drag.track(event, || 7);
            self.ghost = Some(drag.ghost());
            self.steps.extend(update.intents_iter().copied());
            update
        }
    }

    let tile = Rect::new(0., 0., 40., 40.);
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(tile, true, None, 1, 3);
    let route = |components: &mut Components<Tiles>, phase, x: f32, time| {
        let event = PointerEvent::mouse(MouseButton::Primary, phase, [x, 20.], [400., 100.], time);
        let hit = hits.routed_hit_scrolled(event.pos, &[]);
        let _ = components.route_mounted_pointer(&mut (), &hits, &[], event, hit);
    };
    let tiles = |components: &Components<Tiles>| -> (Vec<ReorderStep>, Option<Rect>) {
        let tiles = components.iter().next().unwrap();
        (tiles.steps.clone(), tiles.ghost)
    };

    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(Tiles::default());
    route(&mut components, PointerPhase::Down, 20., 1_000_000);
    route(&mut components, PointerPhase::Move, 60., 2_000_000);
    route(&mut components, PointerPhase::Up, 60., 3_000_000);
    assert!(tiles(&components).0.is_empty(), "movement before the hold never lifts the tile");

    for cancel in [false, true] {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Tiles::default());
        route(&mut components, PointerPhase::Down, 20., 10_000_000);
        let _ = components.tick_gesture(&mut (), 10_000_000 + crate::LONG_PRESS_NS);
        assert!(tiles(&components).0.is_empty(), "a hold arms pickup without moving anything");
        route(&mut components, PointerPhase::Move, 120., 600_000_000);
        assert!(components.has_capture());
        route(&mut components, if cancel { PointerPhase::Cancel } else { PointerPhase::Up }, 150., 700_000_000);
        let (steps, ghost) = tiles(&components);
        let end = if cancel { ReorderStep::Cancelled } else { ReorderStep::Dropped([150., 20.]) };
        assert_eq!(steps, [ReorderStep::Moved([120., 20.]), end]);
        assert_eq!(ghost, Some(if cancel { tile } else { tile.translate(130., 0.) }));
        assert!(!components.has_capture());
        assert!(components.iter().next().unwrap().drag.is_some_and(|d| d.is_confirmed(if cancel { 0 } else { 7 })));
    }

    let list = Rect::new(0., 100., 200., 300.);
    let at = |y: f32| PointerEvent::touch(1, PointerPhase::Move, [50., y], [400., 600.], 0);
    let mut drag = ReorderDrag::pickup(0u8, &PointerEvent::touch(1, PointerPhase::Down, [50., 200.], [400., 600.], 0), tile);
    for (y, now, expected) in [(390., 100_000_000, 12.0), (105., 150_000_000, -12.0), (250., 200_000_000, 0.0), (90., 400_000_000, -12.0)] {
        let _ = drag.track(&at(y), || 0);
        assert!((drag.edge_scroll(list, now) - expected).abs() < 0.01, "{y}");
    }
}

#[test]
fn a_long_press_no_handler_takes_leaves_the_tap_to_activate_on_release() {
    use crate::{Component, ComponentInput, Components, GestureOffers};
    use PointerPhase::{Down, Up};

    const BUTTON: u8 = 1;
    const TILE: u8 = 2;
    #[derive(Default)]
    struct Bar { seen: Vec<String> }
    impl Component for Bar {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 100., 100.), None, BUTTON);
            out.hit_raw(Rect::new(100., 0., 100., 100.), None, TILE);
        }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            (if *target == BUTTON { GestureOffers::TAP_YIELDING_DRAGS } else { GestureOffers::TAP | GestureOffers::HOLD }).into()
        }
        fn holds_for_context(_: &(), target: &u8) -> bool { *target == BUTTON }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            self.seen.push(format!("{:?}{}", event.phase, if event.activation().is_some() { " activates" } else { "" }));
            match event.phase {
                Down => Update::consumed().with_capture(),
                _ => Update::consumed().with_release(),
            }
        }
    }

    for (target, at) in [("button", [50., 50.]), ("tile", [150., 50.])] {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Bar::default());
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [400., 400.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [400., 400.], 1., &mut assembly.splice_target());
        let route = |components: &mut Components<Bar>, phase, ms: u64| {
            let event = PointerEvent::touch(1, phase, at, [400., 400.], 1_000_000_000 + ms * 1_000_000);
            let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
            components.route_mounted_pointer(&mut (), &assembly.hits, &[], event, hit).1
        };
        route(&mut components, Down, 0);
        let held = components.tick_gesture(&mut (), 1_000_000_000 + 2 * crate::LONG_PRESS_NS);
        assert!(held.iter().all(|t| t.update.ops.is_empty() && !t.update.consumed), "{target}: nothing takes the long press");
        route(&mut components, Up, 57);
        assert_eq!(components.iter().next().unwrap().seen.last().map(String::as_str), Some("Up activates"), "{target}: the release still taps");
        assert!(!components.has_capture() && components.pressed().is_none(), "{target}: nothing stays captured or pressed");
    }
}

#[test]
fn a_direct_control_owns_every_single_contact_until_a_second_finger_makes_it_a_chord() {
    use crate::{CaptureTransition, ClaimProgress, Component, ComponentInput, Components, DirectionalClaim, GestureOffers};
    use PointerPhase::{Down, Move, Up};

    const BODY: u8 = 1;
    const DIAL: u8 = 2;
    const OTHER: u8 = 3;
    #[derive(Default)]
    struct Panel { seen: Vec<String> }
    impl Component for Panel {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 300., 200.), None, BODY);
            let body = out.begin_hit_children(&BODY);
            out.hit_raw(Rect::new(0., 0., 200., 200.), None, DIAL);
            out.end_hit_children(body);
            out.hit_raw(Rect::new(300., 0., 100., 200.), None, OTHER);
        }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match *target {
                DIAL => GestureOffers::direct_surface() | GestureOffers::MULTI_TAP,
                OTHER => GestureOffers::direct_surface() | GestureOffers::MULTI_TAP | GestureOffers::TRANSFORM,
                _ => GestureOffers::HOLD | GestureOffers::TRANSFORM,
            }.into()
        }
        fn holds_for_context(_: &(), target: &u8) -> bool { *target == DIAL }
        fn directional_claim(_: &(), hit: &RoutedHit<u8, u8>, _: Rect, event: &PointerEvent) -> Option<DirectionalClaim<Self>> {
            (hit.target == DIAL && event.pos[1] > 150.).then(|| DirectionalClaim { axes: [true, true], track: Box::new(|_, _, _| ClaimProgress::Declined) })
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let on = match hit.map(|hit| hit.target) { Some(BODY) => "body ", Some(OTHER) => "other ", _ => "" };
            let (seen, captures) = match input {
                ComponentInput::Pointer(event, _) => (format!("{on}{:?}", event.phase), event.phase == Down && event.pos[0] >= 20.),
                ComponentInput::ContactGesture(gesture) => (format!("{on}{:?} {:?}", gesture.intent, gesture.phase), false),
                ComponentInput::LongPress(_) => (format!("{on}Hold"), false),
                _ => return Update::ignored(),
            };
            self.seen.push(seen);
            if captures { Update::consumed().with_capture() } else { Update::consumed() }
        }
    }

    type Mounted = (Components<Panel>, crate::SceneAssembly<u8, u8>);
    type Steps = Vec<(u64, PointerPhase, [f32; 2], u64)>;
    let mount = || {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Panel::default());
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [400., 400.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [400., 400.], 1., &mut assembly.splice_target());
        (components, assembly)
    };
    let at = |ms: u64| 1_000_000_000 + ms * 1_000_000;
    let route = |(components, assembly): &mut Mounted, source: PointerSource, phase, pos: [f32; 2], ms: u64| {
        let event = PointerEvent::from_source(source, phase, pos, [400., 400.], at(ms));
        let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
        components.route_mounted_pointer(&mut (), &assembly.hits, &[], event, hit).1
    };
    let seen = |(components, _): &Mounted| components.iter().next().unwrap().seen.clone();
    let idle = |(components, _): &Mounted| !components.has_capture() && components.pressed().is_none();
    let hold = |mounted: &mut Mounted| { let _ = mounted.0.tick_gesture(&mut (), at(2 * crate::LONG_PRESS_NS / 1_000_000)); };

    for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 0 }, PointerSource::Touch { id: 1 }] {
        let mut dial = mount();
        assert!(matches!(route(&mut dial, source, Down, [50., 50.], 0), CaptureTransition::Started(..)));
        assert_eq!(seen(&dial), ["Down"], "{source:?}: the press arrives with the contact");
        hold(&mut dial);
        route(&mut dial, source, Up, [50., 50.], 1_100);
        assert_eq!(seen(&dial), ["Down", "Up"], "{source:?}: a still hold stays with the control, not its context hold or the body's");
        assert!(idle(&dial));

        let mut dial = mount();
        route(&mut dial, source, Down, [50., 50.], 0);
        hold(&mut dial);
        route(&mut dial, source, Move, [90., 50.], 1_100);
        route(&mut dial, source, Up, [90., 50.], 1_200);
        assert_eq!(seen(&dial), ["Down", "Move", "Up"], "{source:?}: a drag after a hold is the same press");
    }

    let (dial, on_dial, other, margin) = ([50., 50.], [120., 50.], [350., 50.], [10., 50.]);
    let pinch = |a: [f32; 2], b: [f32; 2], ms: u64| [(1, Move, [a[0] - 30., a[1]], ms), (2, Move, [b[0] + 30., b[1]], ms + 10), (1, Up, a, ms + 20), (2, Up, b, ms + 30)];
    let quick_pair = |a, b| vec![(1, Down, a, 0), (2, Down, b, 20), (1, Up, a, 60), (2, Up, b, 70)];
    let drifting_pair = |a: [f32; 2], b: [f32; 2]| {
        let (to_a, to_b) = ([a[0], a[1] + 12.], [b[0], b[1] + 12.]);
        vec![(1, Down, a, 0), (2, Down, b, 20), (1, Move, to_a, 40), (2, Move, to_b, 42), (1, Move, to_a, 48), (1, Up, to_a, 60), (2, Up, to_b, 70)]
    };
    let rows: Vec<(&str, Steps, Vec<&str>)> = vec![
        ("a quick second finger cancels the press and the pair taps the control", quick_pair(dial, on_dial), vec!["Down", "Cancel", "Tap(2) Up"]),
        ("a quick pinch goes to the body that offers it", [(1, Down, dial, 0), (2, Down, on_dial, 20)].into_iter().chain(pinch(dial, on_dial, 40)).collect(),
            vec!["Down", "Cancel", "body Transform Move", "body Transform Move", "body Transform Up"]),
        ("a quick finger on another control is a chord attempt that changes nothing", quick_pair(dial, other), vec!["Down", "Cancel"]),
        ("an uncaptured press still makes the chord", quick_pair(margin, on_dial), vec!["Down", "Tap(2) Up"]),
        ("whichever finger lands first", quick_pair(on_dial, margin), vec!["Down", "Cancel", "Tap(2) Up"]),
        ("a late finger where no pinch is shared leaves the press alone", vec![(1, Down, dial, 0), (2, Down, other, 600), (2, Up, other, 650), (1, Up, dial, 700)],
            vec!["Down", "Up"]),
        ("a late finger on a shared pinch takes the press", [(1, Down, dial, 0), (2, Down, on_dial, 600)].into_iter().chain(pinch(dial, on_dial, 620)).collect(),
            vec!["Down", "Cancel", "body Transform Move", "body Transform Move", "body Transform Up"]),
        ("a late pair that only taps changes nothing", vec![(1, Down, dial, 0), (2, Down, on_dial, 600), (1, Up, dial, 620), (2, Up, on_dial, 630)], vec!["Down", "Cancel"]),
        ("a drifting pair taps the control and the body puts its pinch back", drifting_pair(dial, on_dial),
            vec!["Down", "Cancel", "body Transform Move", "body Transform Move", "body Transform Cancel", "Tap(2) Up"]),
        ("a drifting pair on a control with its own pinch puts that back and taps", drifting_pair([320., 50.], [380., 50.]),
            vec!["other Down", "other Cancel", "other Transform Move", "other Transform Move", "other Transform Cancel", "other Tap(2) Up"]),
        ("a finger that lands while a pair lifts changes nothing", vec![(1, Down, dial, 0), (2, Down, on_dial, 20), (1, Up, dial, 60), (3, Down, dial, 65), (2, Up, on_dial, 70), (3, Up, dial, 90)],
            vec!["Down", "Cancel"]),
        ("a finger after the drag starts leaves it alone", vec![(1, Down, dial, 0), (1, Move, [90., 50.], 10), (2, Down, on_dial, 20), (1, Move, [100., 60.], 30),
            (2, Up, on_dial, 40), (1, Up, [100., 60.], 50)], vec!["Down", "Move", "Move", "Up"]),
    ];
    for (row, steps, expected) in rows {
        let mut mounted = mount();
        for (i, &(finger, phase, pos, ms)) in steps.iter().enumerate() {
            let transition = route(&mut mounted, PointerSource::Touch { id: finger }, phase, pos, ms);
            if i == 0 { assert_eq!(seen(&mounted), expected[..1], "{row}: the press arrives with the contact"); }
            if i == 1 && expected.get(1) == Some(&"Cancel") {
                assert_eq!(transition, CaptureTransition::Cancelled(PointerSource::Touch { id: 1 }), "{row}");
                assert!(mounted.0.captured_owner().is_none() && mounted.0.pressed().is_none(), "{row}: the cancel releases the press");
            }
        }
        assert_eq!(seen(&mounted), expected, "{row}");
        assert!(idle(&mounted), "{row}: nothing stays captured or pressed");
    }

    let edge = [50., 180.];
    for (row, lift, expected) in [("a tap", edge, vec!["Down", "Up"]), ("a drag the claim declines", [90., 180.], vec!["Down", "Move", "Up"])] {
        let mut mounted = mount();
        route(&mut mounted, PointerSource::Touch { id: 1 }, Down, edge, 0);
        if lift != edge { route(&mut mounted, PointerSource::Touch { id: 1 }, Move, lift, 20); }
        route(&mut mounted, PointerSource::Touch { id: 1 }, Up, lift, 40);
        assert_eq!(seen(&mounted), expected, "{row} on an edge claim still reaches the control");
    }

    let (mut components, assembly) = mount();
    let mut shell: crate::WindowShell<u8, (), u8, u8> = crate::WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
    for (source, phase, pos, ms) in [(PointerSource::Touch { id: 1 }, Down, margin, 0), (PointerSource::Pen { tool_id: 0 }, Down, dial, 20),
        (PointerSource::Pen { tool_id: 0 }, Up, dial, 40), (PointerSource::Touch { id: 1 }, Up, margin, 60),
        (PointerSource::Touch { id: 2 }, Down, dial, 1_100), (PointerSource::Touch { id: 2 }, Up, dial, 1_120)] {
        let _ = { let __ev = PointerEvent::from_source(source, phase, pos, [400., 400.], at(ms)); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut components, __press, &mut shell, __ev, |_, _| ()) };
    }
    let mounted = (components, assembly);
    assert_eq!(seen(&mounted), ["Down", "Down", "Up", "Down", "Up"], "a pen retires a finger's uncaptured press so the next finger presses at once");
    assert!(!mounted.0.has_capture() && mounted.0.pressed().is_none());
}

#[test]
fn a_tapping_control_shows_its_press_at_once_yields_unclaimed_drags_to_its_ancestor_and_keeps_its_taps() {
    use crate::{Component, ComponentInput, Components, GestureOffers};

    const BODY: u8 = 1;
    const BUTTON: u8 = 2;
    struct Probe { button: GestureOffers, body: GestureOffers, received: Vec<(u8, PointerPhase)> }
    struct Panel;
    impl Component for Panel {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = Probe;
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 200., 100.), None, BODY);
            let body = out.begin_hit_children(&BODY);
            out.hit_raw(Rect::new(20., 20., 40., 40.), None, BUTTON);
            out.end_hit_children(body);
        }
        fn gesture_offers(probe: &Probe, target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            (if *target == BUTTON { probe.button } else { probe.body }).into()
        }
        fn handle(&mut self, probe: &mut Probe, hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            if let Some(hit) = hit { probe.received.push((hit.target, event.phase)); }
            match event.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Up | PointerPhase::Cancel => Update::consumed().with_release(),
                _ => Update::consumed(),
            }
        }
    }

    let pressed = |components: &Components<Panel>| components.pressed().map(|(_, target)| *target);
    let (yielding, holding) = (GestureOffers::TAP_YIELDING_DRAGS, GestureOffers::TAP | GestureOffers::HOLD);
    for (button, body, axis, drag_owner) in [(yielding, GestureOffers::drag(crate::DragClaim::Both), [1., 0.], BODY), (yielding, GestureOffers::scroll(contact_gestures::Axis::Vertical), [0., 1.], BODY),
        (yielding, GestureOffers::NONE, [1., 0.], BUTTON), (holding, GestureOffers::drag(crate::DragClaim::Both), [1., 0.], BODY)] {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Panel);
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200., 100.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [200., 100.], 1., &mut assembly.splice_target());
        let mut probe = Probe { button, body, received: Vec::new() };
        let mut route = |components: &mut Components<Panel>, phase, travel: f32, ms: u64| {
            let event = PointerEvent::touch(1, phase, [40. + axis[0] * travel, 40. + axis[1] * travel], [200., 100.], ms * 1_000_000);
            let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
            let _ = components.route_mounted_pointer(&mut probe, &assembly.hits, &[], event, hit);
            std::mem::take(&mut probe.received)
        };

        let mut dragged = route(&mut components, PointerPhase::Down, 0., 10);
        assert_eq!(pressed(&components), Some(BUTTON), "{body:?}: a finger press shows on the control at once");
        dragged.extend(route(&mut components, PointerPhase::Move, 30., 20));
        assert_eq!(pressed(&components) == Some(BUTTON), drag_owner == BUTTON, "{body:?}: a drag won elsewhere drops the press");
        dragged.extend(route(&mut components, PointerPhase::Up, 50., 30));
        assert_eq!(dragged.first(), Some(&(drag_owner, PointerPhase::Down)), "{body:?}: {dragged:?}");
        assert!(dragged.iter().all(|(target, _)| *target == drag_owner), "{body:?}: {dragged:?}");
        assert_eq!(pressed(&components), None);

        let mut tapped = route(&mut components, PointerPhase::Down, 0., 1_000);
        assert_eq!(pressed(&components), Some(BUTTON));
        assert!(tapped.is_empty() || drag_owner == BUTTON, "{body:?}: activation waits for the release");
        tapped.extend(route(&mut components, PointerPhase::Up, 1., 1_050));
        assert_eq!(tapped, [(BUTTON, PointerPhase::Down), (BUTTON, PointerPhase::Up)], "{body:?}: a tap stays on the control");
        assert_eq!(pressed(&components), None);
    }
}

#[test]
fn a_pull_out_press_waits_for_the_threshold_and_the_source_edge_then_follows_to_release() {
    use crate::{PullOut, PullStep};
    let threshold = PointerEvent::touch(1, PointerPhase::Move, [0.; 2], [1.; 2], 0).slop();
    let source = Rect::new(0., 0., 100., 40.);
    let event = |phase, x: f32, y: f32| PointerEvent::touch(1, phase, [x, y], [400., 300.], 0);
    let mut tap = PullOut::press(&event(PointerPhase::Down, 50., 20.), source);
    assert_eq!(tap.track(&event(PointerPhase::Move, 50., 20. + threshold - 1.)), PullStep::Pending);
    assert_eq!(tap.track(&event(PointerPhase::Up, 50., 20.).delivered(true, None, 1, None)), PullStep::Clicked);

    let mut drifted_tap = PullOut::press(&event(PointerPhase::Down, 10., 20.), source);
    assert_eq!(drifted_tap.track(&event(PointerPhase::Move, 30., 20.)), PullStep::Pending);
    assert_eq!(drifted_tap.track(&event(PointerPhase::Up, 30., 20.).delivered(true, None, 1, None)), PullStep::Clicked);

    let mut pull = PullOut::press(&event(PointerPhase::Down, 50., 30.), source);
    assert_eq!(pull.track(&event(PointerPhase::Move, 50., 39.)), PullStep::Pending, "the threshold alone keeps the source's contact");
    assert_eq!(pull.track(&PointerEvent::touch(2, PointerPhase::Move, [50., 200.], [400., 300.], 0)), PullStep::Pending, "another contact cannot pull");
    assert_eq!(pull.track(&event(PointerPhase::Move, 50., 41.)), PullStep::Pulled);
    assert!(pull.is_pulled());
    assert_eq!(pull.track(&event(PointerPhase::Move, 20., 10.)), PullStep::Following, "a pulled contact follows even back over its source");
    assert_eq!(pull.track(&event(PointerPhase::Up, 20., 10.)), PullStep::Released);

    let mut dragged = PullOut::press(&event(PointerPhase::Down, 10., 20.), source);
    assert_eq!(dragged.track(&event(PointerPhase::Move, 30., 20.)), PullStep::Pending);
    assert_eq!(dragged.track(&event(PointerPhase::Up, 30., 20.)), PullStep::Cancelled, "an unactivated release inside the source is not a click");
}

#[test]
fn mp6_a_mouse_reveals_the_hovered_scrollbar_until_two_seconds_after_its_last_motion_or_wheel_as_gtk_indicators_do() {
    use crate::{MouseButton, PointerSource, PrimaryInput, WindowShell, SCROLLBAR_FADE_DELAY_NS as DELAY};
    use crate::widget::ScrollbarPresentation as P;
    let mut scrolls = ctk_scene::ScrollTree::new();
    let scroll = scrolls.push(ScrollNode { offset: SyncedScrollOffset::new([0.0, 0.0]), content_size: Size::new(100.0, 300.0),
        viewport_size: Size::new(100.0, 100.0), transform: TransformId::ROOT });
    let (key, other) = (ScrollAreaKey(1), ScrollAreaKey(2));
    let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push_scroll_viewport(Rect::new(0., 0., 100., 100.), scroll, 1, key);
    let areas = hits.scroll_bindings(&scrolls, |key| Some(*key));
    let components = crate::Components::<ToyComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    let mut shell: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE).with_primary_input(PrimaryInput::Mouse);
    let mouse = Some(PointerSource::Mouse { button: MouseButton::Primary });
    assert_eq!(shell.scrollbars().presentation(key, false), Some(P::Overlay), "a resting window shows no indicator");
    shell.remember_hover(Some([20., 20.]), mouse, Default::default());
    assert!(shell.sync_scroll_hover(&areas, 1_000));
    assert_eq!((shell.scrollbars().presentation(key, false), shell.scrollbars().presentation(other, false)), (Some(P::Always), Some(P::Overlay)),
        "motion over an area reveals only its indicator");
    assert_eq!(shell.next_timer_ns(&components), Some(1_000 + DELAY), "the window wakes when the indicator fades");
    assert!(!shell.sync_scroll_hover(&areas, 1_000 + DELAY - 1) && shell.scrollbars().presentation(key, false) == Some(P::Always));
    assert!(shell.sync_scroll_hover(&areas, 1_000 + DELAY), "a resting mouse lets it fade");
    assert_eq!((shell.scrollbars().presentation(key, false), shell.next_timer_ns(&components)), (Some(P::Overlay), None));
    assert!(shell.observe_wheel(5 * DELAY) && shell.scrollbars().presentation(key, false) == Some(P::Always), "a wheel scroll reveals it again");
    shell.remember_hover(Some([30., 20.]), mouse, Default::default());
    assert!(!shell.sync_scroll_hover(&areas, 5 * DELAY + DELAY / 2));
    assert!(!shell.sync_scroll_hover(&areas, 6 * DELAY + 1), "motion restarts the delay");
    assert!(shell.sync_scroll_hover(&areas, 6 * DELAY + DELAY / 2) && shell.scrollbars().presentation(key, true) == Some(P::Always),
        "an active scroll drag keeps it shown");
}

#[test]
fn l15_a_touch_primary_shell_hides_scrollbars_until_a_mouse_is_seen() {
    use crate::{MouseButton, PointerSource, PrimaryInput, WindowShell};
    let touch: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE).with_primary_input(PrimaryInput::Touch);
    let key = crate::ScrollAreaKey(1);
    assert_eq!((touch.mouse_input(), touch.scrollbars().presentation(key, false)), (Some(false), None), "a touch-first window starts without scrollbars");
    assert!(touch.scrollbars().presentation(key, true).is_some(), "a touch scroll reveals its scroller");
    let mut touch = touch;
    touch.observe_input_device(PointerSource::Mouse { button: MouseButton::Primary });
    assert!(touch.scrollbars().presentation(key, false).is_some(), "a mouse brings scrollbars back");
    let unknown: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
    assert_eq!(unknown.mouse_input(), None, "a window without a declared primary input has observed none");
}

#[test]
fn a_part_activates_on_release_unless_it_declares_press_and_only_declared_handles_start_container_drags() {
    use crate::{ActivateOn, Component, ComponentInput, Components, ContainerHandle, WindowShell};

    type Seen = std::rc::Rc<std::cell::RefCell<Vec<(u8, PointerPhase, bool, Option<ContainerHandle>)>>>;
    struct Probe(Seen);
    impl Component for Probe {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn activate_on(_: &(), target: &u8) -> ActivateOn { if *target == 3 { ActivateOn::Press } else { ActivateOn::Release } }
        fn container_handle(_: &(), target: &u8) -> Option<ContainerHandle> { (*target == 2).then_some(ContainerHandle::Grip) }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            self.0.borrow_mut().push((hit.map_or(0, |h| h.target), event.phase, event.activation().is_some(), event.container_drag().map(|c| c.handle())));
            crate::button_pointer_update(event, Update::consumed)
        }
    }

    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    for (target, x) in [(1u8, 0.), (2, 100.), (3, 200.)] {
        hits.push_shaped_cursor(Rect::new(x, 0., 100., 100.), ShapeKind::Squircle, Radii::ZERO, CursorIcon::Default, true, None, 1, target);
    }
    let press = |path: &[(PointerPhase, f32)]| {
        let mut shell: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let seen = Seen::default();
        components.push(Probe(seen.clone()));
        for (step, (phase, x)) in path.iter().enumerate() {
            let _ = { let __ev = PointerEvent::mouse(MouseButton::Primary, *phase, [*x, 50.], [400., 100.], step as u64 * 10_000_000); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut components, __press, &mut shell, __ev, |_, _| ()) };
        }
        seen.take()
    };
    use PointerPhase::{Down, Move, Up};
    assert_eq!(press(&[(Down, 50.), (Up, 52.)]), vec![(1, Down, false, None), (1, Up, true, None)]);
    assert_eq!(press(&[(Down, 50.), (Move, 90.), (Up, 52.)]), vec![(1, Down, false, None), (1, Move, false, None), (1, Up, true, None)]);
    assert_eq!(press(&[(Down, 50.), (Move, 109.), (Up, 52.)]), vec![(1, Down, false, None), (1, Move, false, None), (1, Up, false, None)]);
    assert_eq!(press(&[(Down, 150.), (Up, 150.)]), vec![(2, Down, false, Some(ContainerHandle::Grip)), (2, Up, true, None)]);
    assert_eq!(press(&[(Down, 250.), (Up, 250.)]), vec![(3, Down, true, None), (3, Up, false, None)]);
}

#[test]
fn a_mouse_press_holds_only_on_parts_that_declare_a_mouse_hold() {
    use crate::{Component, ComponentInput, Components, WindowShell};

    type Held = std::rc::Rc<std::cell::RefCell<Vec<u8>>>;
    struct Rows(Held);
    impl Component for Rows {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn holds_from_mouse(_: &(), target: &u8) -> bool { *target == 2 }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                ComponentInput::Pointer(event, _) if event.phase == PointerPhase::Down => Update::consumed().with_capture().with_long_press(),
                ComponentInput::LongPress(_) => { self.0.borrow_mut().extend(hit.map(|h| h.target)); Update::consumed() }
                _ => Update::consumed().with_release(),
            }
        }
    }

    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    for (target, x) in [(1u8, 0.), (2, 100.)] {
        hits.push_shaped_cursor(Rect::new(x, 0., 100., 100.), ShapeKind::Squircle, Radii::ZERO, CursorIcon::Default, true, None, 1, target);
    }
    for (x, expected) in [(50., vec![]), (150., vec![2u8])] {
        let held = Held::default();
        let mut shell: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Rows(held.clone()));
        let _ = { let __ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [x, 50.], [400., 100.], 10_000_000); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut components, __press, &mut shell, __ev, |_, _| ()) };
        let _ = components.tick_gesture(&mut (), 10_000_000 + crate::LONG_PRESS_NS);
        assert_eq!(held.take(), expected, "mouse hold at x {x}");
    }
}

#[test]
fn a_hit_container_covers_its_children_without_being_a_target_and_children_must_nest() {
    struct Bubble(bool);
    impl crate::Component for Bubble {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            if self.0 {
                out.hit_raw(Rect::new(30., 10., 20., 20.), None, 4);
                let row = out.begin_hit_children(&4);
                out.hit_raw(Rect::new(10., 10., 10., 10.), None, 5);
                out.end_hit_children(row);
                return;
            }
            let container = out.begin_hit_container(1);
            out.hit_raw(Rect::new(30., 10., 20., 20.), None, 1);
            out.hit_raw(Rect::new(5., 5., 10., 10.), None, 2);
            out.hit_raw(Rect::new(60., 30., 10., 5.), None, 3);
            out.end_hit_container(container);
        }
    }
    let build = |escapes| {
        let mut components = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Bubble(escapes));
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [80., 40.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [80., 40.], 1., &mut assembly.splice_target());
        assembly
    };
    let assembly = build(false);
    let path = |point| assembly.hits.hit_path(point, &[]).map(|(r, rect)| (r.target, rect)).collect::<Vec<_>>();
    assert_eq!(path([8., 8.]), [(2, Rect::new(5., 5., 10., 10.)), (1, Rect::new(5., 5., 65., 30.))]);
    assert!(path([55., 15.]).is_empty(), "the gap between the parts is no target");
    assert_eq!(assembly.hits.iter().map(|(_, target)| *target).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(std::panic::catch_unwind(|| build(true)).is_err(), cfg!(debug_assertions), "a child outside its parent row");
}

#[test]
fn the_wheel_goes_to_the_innermost_wheel_control_that_takes_it_then_the_innermost_scrollable_area() {
    struct Page { view: crate::ScrollView, takes: bool }
    impl crate::Component for Page {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = f32;
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 100., 100.), None, 1);
            let body = out.begin_hit_children(&1);
            out.hit_raw(Rect::new(0., 0., 100., 20.), None, 2);
            out.hit_raw(Rect::new(0., 40., 100., 20.), None, 3);
            out.end_hit_children(body);
        }
        fn scroll_area(max: &f32, target: &u8) -> Option<crate::ScrollBinding> {
            let scroll_id = ctk_scene::ScrollTree::default().push(ScrollNode { offset: SyncedScrollOffset::default(), content_size: Size::new(100., 100.),
                viewport_size: Size::new(100., 100.), transform: TransformId::ROOT });
            (*target == 1).then_some(crate::ScrollBinding { built_offset_y: 0., scroll_id, transform_id: TransformId::ROOT,
                viewport_rect: Rect::new(0., 0., 100., 100.), max_scroll_y: *max, axis: contact_gestures::Axis::Vertical })
        }
        fn takes_wheel(_: &f32, target: &u8) -> bool { *target == 2 }
        fn scroll_view<'a, 'b>(&'a mut self, _: &'a mut f32, target: &u8) -> Option<&'a mut crate::ScrollView> { (*target == 1).then_some(&mut self.view) }
        fn handle(&mut self, _: &mut f32, hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            let taken = self.takes && matches!(input, crate::ComponentInput::Scroll(_)) && hit.map(|h| h.target) == Some(2);
            if taken { Update::intent(()) } else { Update::ignored() }
        }
    }
    #[derive(Debug, PartialEq)]
    enum Took { Control, Area, Nothing }
    let wheel = |takes: bool, mut max: f32, y: f32| {
        let mut components = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Page { view: crate::ScrollView::new(crate::ScrollAreaKey(9)), takes });
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [100., 100.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [100., 100.], 1., &mut assembly.splice_target());
        match components.route_wheel(&mut max, &assembly.hits, &[], &crate::ScrollInput::new([50., y], [0., 30.], 1)) {
            Some(update) if update.ops.iter().any(|op| matches!(op, crate::UpdateOp::Effect(Effect::ScrollTo(crate::ScrollAreaKey(9), 30.)))) => Took::Area,
            Some(update) if !update.ops.is_empty() => Took::Control,
            _ => Took::Nothing,
        }
    };
    assert_eq!(wheel(true, 100., 10.), Took::Control, "a wheel control inside a scroll area takes the wheel first");
    assert_eq!(wheel(false, 100., 10.), Took::Area, "a control that declines passes it to the enclosing area");
    assert_eq!(wheel(true, 100., 50.), Took::Area, "any other part scrolls its innermost area");
    assert_eq!(wheel(true, 0., 50.), Took::Nothing, "an area with nothing to scroll does not take the wheel");
}

#[test]
fn a_scheduled_deadline_wakes_the_window_once_fires_its_update_and_a_key_holds_one_deadline() {
    use crate::{Component, Components, WindowShell};
    struct Quiet;
    impl Component for Quiet {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
    }
    let mut shell: WindowShell<u8, (), u8, u8> = WindowShell::new(0, 0, [90, 91, 92], ctk_scene::CornerCurve::SQUIRCLE);
    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(Quiet);
    let style = crate::TooltipCatalog::tooltip_style(&crate::DefaultTheme::dark(), crate::DefaultClass, crate::SurfaceTone::Opaque);
    components.schedule(7, Some((300, Update::intent(1))));
    components.schedule(7, Some((200, Update::intent(2))));
    components.schedule(8, Some((500, Update::intent(3))));
    components.schedule(9, Some((100, Update::intent(4))));
    components.schedule(9, None);
    assert_eq!(components.next_timer_ns(), Some(200), "rescheduling a key replaces its deadline and None cancels it");
    let fired = |out: crate::TimerDispatch<u8>| out.general.ops.into_iter().filter_map(|op| match op { crate::UpdateOp::Intent(i) => Some(i), _ => None }).collect::<Vec<_>>();
    assert_eq!(fired(crate::dispatch_timers(&mut components, &mut shell, 199, &style, |_| ())), Vec::<u8>::new());
    assert_eq!(fired(crate::dispatch_timers(&mut components, &mut shell, 200, &style, |_| ())), vec![2]);
    assert_eq!(fired(crate::dispatch_timers(&mut components, &mut shell, 400, &style, |_| ())), Vec::<u8>::new(), "a deadline fires once");
    assert_eq!(components.next_timer_ns(), Some(500));
}

#[test]
fn a_horizontal_scroll_offsets_hits_sideways_and_scrolls_by_wheel_and_drag_along_x() {
    use contact_gestures::Axis;
    use crate::{PaintCtx, SubtreeBuilder};

    let pool = crate::StableTransformPool::<u32>::new();
    let mut out: SubtreeBuilder<u32, u8> = SubtreeBuilder::new([300.0, 200.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let scope = {
        let mut ctx = PaintCtx::from_builder(&mut out);
        ctx.with_scroll(&pool, crate::ScrollSpec { key: 1, viewport: Rect::new(0.0, 0.0, 200.0, 40.0), content_height: 500.0, offset_y: 60.0, axis: Axis::Horizontal },
            |_, _| 99, |ctx, scope| {
                assert_eq!((scope.offset_y, scope.max_scroll_y), (60.0, 300.0));
                assert_eq!(ctx.hit(Rect::new(100.0, 5.0, 50.0, 30.0), 7).expect("visible chip").x, 40.0);
                assert!(ctx.hit(Rect::new(400.0, 5.0, 50.0, 30.0), 8).is_none(), "a chip right of the viewport takes no hit");
                scope
            })
    };
    let node = *out.scrolls.get(scope.scroll_id).unwrap();
    assert_eq!((node.offset.current(), node.max_scroll()), ([60.0, 0.0], [300.0, 0.0]));
    let axis = crate::motion::scroll_axis(&node);
    let binding = &crate::ScrollBinding { built_offset_y: axis.along(node.offset.current()), scroll_id: scope.scroll_id, transform_id: node.transform,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 40.0), max_scroll_y: axis.along(node.max_scroll()), axis };
    assert_eq!((binding.axis, binding.max_scroll_y, binding.built_offset_y, binding.length()), (Axis::Horizontal, 300.0, 60.0, 200.0));
    let live = ScrollHitOffset { scroll_id: scope.scroll_id, viewport_rect: binding.viewport_rect, delta_y: 60.0 - 100.0, offset_y: Some(100.0), axis, coasting: false };
    assert_eq!(live.shift(Rect::new(40.0, 5.0, 50.0, 30.0)), Rect::new(0.0, 5.0, 50.0, 30.0));

    assert_eq!(crate::wheel_delta(Axis::Horizontal, [0.0, 24.0]), 24.0, "a plain wheel scrolls a sideways strip as GTK does");
    assert_eq!(crate::wheel_delta(Axis::Horizontal, [-12.0, 24.0]), -12.0);
    assert_eq!(crate::wheel_delta(Axis::Vertical, [-12.0, 24.0]), 24.0);
    let mut harness = ScrollChainHarness::new(ScrollAreaKey(5), *binding, 0.0);
    assert_eq!(
        harness.wheel(&crate::ScrollInput::new([100.0, 20.0], [0.0, 30.0], 0)).unwrap().effects_vec(),
        vec![Effect::CancelFling(ScrollAreaKey(5)), Effect::ScrollTo(ScrollAreaKey(5), 30.0)],
    );
    let _ = harness.route(PointerEvent::touch(1, PointerPhase::Down, [150.0, 20.0], [300.0, 200.0], 1_000_000));
    let (moved, _) = harness.route(PointerEvent::touch(1, PointerPhase::Move, [110.0, 26.0], [300.0, 200.0], 9_000_000));
    assert_eq!(moved.effects_vec(), vec![Effect::ScrollTo(ScrollAreaKey(5), 70.0)], "a finger moving left 40 px pans 40 px, ignoring the vertical wobble");
}

#[test]
fn horizontal_scroll_clips_and_projects_mounted_button_and_a11y_bounds() {
    use contact_gestures::Axis;
    use crate::paint::{ButtonParent, MountedButton};
    use crate::{PaintCtx, SubtreeBuilder};

    let pool = crate::StableTransformPool::<u32>::new();
    let mount = crate::MountId::new(crate::WidgetId::next(), crate::MountGeneration::INITIAL);
    let mut out: SubtreeBuilder<crate::LocalHit, u8> =
        SubtreeBuilder::new([300.0, 200.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let viewport = Rect::new(20.0, 10.0, 160.0, 34.0);
    let root = accesskit::NodeId(1);
    let partial_node = accesskit::NodeId(2);
    let mid_node = accesskit::NodeId(3);
    let offscreen_node = accesskit::NodeId(4);
    let clipped_node = accesskit::NodeId(5);
    let scope = {
        let mut ctx = PaintCtx::from_builder(&mut out);
        ctx.with_scroll(
            &pool,
            crate::ScrollSpec { key: 1, viewport, content_height: 400.0, offset_y: 30.0, axis: Axis::Horizontal },
            |_, _| crate::LocalHit::probe(mount, 99),
            |ctx, scope| {
                let partial = Rect::new(20.0, 10.0, 60.0, 34.0);
                let _ = MountedButton { hit: crate::LocalHit::probe(mount, 1), node: partial_node, enabled: true }
                    .bind(ctx, 1u8, partial, ButtonParent::Node(root), || crate::a11y::action_button("Recent", partial));
                let mid = Rect::new(90.0, 10.0, 60.0, 34.0);
                let _ = MountedButton { hit: crate::LocalHit::probe(mount, 2), node: mid_node, enabled: true }
                    .bind(ctx, 1u8, mid, ButtonParent::Node(root), || crate::a11y::action_button("Blend", mid));
                let off = Rect::new(250.0, 10.0, 60.0, 34.0);
                let _ = MountedButton { hit: crate::LocalHit::probe(mount, 3), node: offscreen_node, enabled: true }
                    .bind(ctx, 1u8, off, ButtonParent::Node(root), || crate::a11y::action_button("Off", off));
                let wider_clip = Rect::new(0.0, 0.0, 300.0, 200.0);
                ctx.a11y_owned_scrolled(Some(root), clipped_node, 1u8, partial, wider_clip, || crate::a11y::action_button("Chip", partial));
                scope
            },
        )
    };
    let subtree = out.finish(1, None, Rect::new(0.0, 0.0, 300.0, 200.0), false, |_| 1u8);
    let mut tree = crate::a11y::TreeBuilder::new(root, root);
    let mut bounds = std::collections::HashMap::new();
    subtree.emit_declared_a11y([0.0, 0.0], |_| None, &[], &mut tree, &mut bounds);
    let root_node = crate::a11y::container_node(accesskit::Role::Group, "strip", "Strip", crate::a11y::ak_rect(viewport), Vec::new());
    let built = tree.finish(root_node);
    let bounds_of = |nodes: &[(accesskit::NodeId, accesskit::Node)], id| {
        nodes.iter().find(|(nid, _)| *nid == id).and_then(|(_, n)| n.bounds())
    };
    assert_eq!(bounds_of(&built.update.nodes, partial_node), Some(crate::a11y::ak_rect(Rect::new(20.0, 10.0, 30.0, 34.0))));
    assert_eq!(bounds_of(&built.update.nodes, mid_node), Some(crate::a11y::ak_rect(Rect::new(60.0, 10.0, 60.0, 34.0))));
    assert_eq!(bounds_of(&built.update.nodes, offscreen_node), None);
    assert_eq!(bounds_of(&built.update.nodes, clipped_node), Some(crate::a11y::ak_rect(Rect::new(20.0, 10.0, 30.0, 34.0))));

    let mut projected = built.update.clone();
    for (id, node) in &mut projected.nodes {
        if let Some(tb) = bounds.get(id) {
            tb.apply(node, |tx| (tx == scope.transform).then_some(100.0), |_| None);
        }
    }
    assert_eq!(bounds_of(&projected.nodes, partial_node), None);
    assert_eq!(bounds_of(&projected.nodes, mid_node), Some(crate::a11y::ak_rect(Rect::new(20.0, 10.0, 30.0, 34.0))));
    assert_eq!(bounds_of(&projected.nodes, offscreen_node), Some(crate::a11y::ak_rect(Rect::new(150.0, 10.0, 30.0, 34.0))));
}

#[test]
fn optimistic_value_suppresses_stale_snapshots_until_acknowledged() {
    let mut state: crate::OptimisticValue<Option<u64>> = crate::OptimisticValue::new();
    let authoritative_closed = None;
    let authoritative_open = Some(7);

    state.set(Some(7), None);
    assert!(state.arm_ack(10));
    assert!(!state.arm_ack(11));
    assert_eq!(*state.resolve(&authoritative_closed), Some(7));
    assert!(!state.reconcile(9));
    assert_eq!(*state.resolve(&authoritative_closed), Some(7));

    state.set(None, Some(15));
    for stale_seq in [9, 10, 14] {
        assert!(!state.reconcile(stale_seq));
        assert_eq!(*state.resolve(&authoritative_open), None);
    }

    assert!(state.reconcile(15));
    assert!(!state.is_pending());
    assert_eq!(*state.resolve(&authoritative_closed), None);
}

#[path = "contact_matrix_tests.rs"]
mod contact_matrix_tests;

#[test]
fn acked_seq_holds_watermark_below_deferred_actions_until_they_settle() {
    let mut ack = crate::AckedSeq::new();
    assert_eq!(ack.get(), 0);

    ack.acknowledge(10, None);
    assert_eq!(ack.get(), 10);

    ack.acknowledge(12, Some(12));
    assert_eq!(ack.get(), 10);

    ack.acknowledge(13, Some(12));
    assert_eq!(ack.get(), 10);

    ack.acknowledge(14, Some(12));
    assert_eq!(ack.get(), 10);

    ack.reconcile(Some(14));
    assert_eq!(ack.get(), 13);

    ack.reconcile(None);
    assert_eq!(ack.get(), 14);
}

#[test]
fn button_paint_interactive_and_mounted_control_share_shaped_hit_geometry() {
    let theme = crate::DefaultTheme::dark();
    let mut builder = SubtreeBuilder::<u32, u8>::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::default(), ctk_scene::CornerCurve::SQUIRCLE);
    let mut ctx = crate::PaintCtx::from_builder(&mut builder);
    let sq = Rect::new(10.0, 10.0, 54.0, 54.0);
    crate::Button::new(crate::DefaultButtonClass::Standard, sq)
        .icon("layer-plus-symbolic")
        .icon_size(24.0)
        .radius(27.0)
        .state(crate::Interaction::HOVER)
        .paint_interactive(&mut ctx, &theme, 1, None);
    let ci = Rect::new(80.0, 10.0, 40.0, 40.0);
    crate::Button::new(crate::DefaultButtonClass::Standard, ci)
        .circle()
        .state(crate::Interaction::HOVER)
        .paint_interactive(&mut ctx, &theme, 2, None);
    let mounted_rect = Rect::new(10.0, 80.0, 54.0, 54.0);
    let painted = crate::Button::new(crate::DefaultButtonClass::Standard, mounted_rect)
        .icon("layer-plus-symbolic")
        .icon_size(24.0)
        .radius(27.0)
        .state(crate::Interaction::HOVER)
        .paint_declared(&mut ctx, &theme);
    assert_eq!(painted.shape, ShapeKind::Squircle);
    assert_eq!(painted.radii, Radii::uniform(27.0));
    assert_eq!(painted.hit_shape(), crate::paint::MountedHitShape::Shaped(ShapeKind::Squircle, Radii::uniform(27.0)));

    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    let subtree = builder.finish_owned(1, 0u8);
    subtree.splice_into([0.0, 0.0], false, true, &mut assembly.splice_target(), |_| 0u8);
    let (scene, hits) = assembly.finalize([200.0, 200.0], 1, true, 0, &mut crate::PodDamageTracker::new(), &mut CompositorMotionState::new());

    let sq_quad = scene.display_list.commands.iter().find_map(|c| match *c {
        DrawCmd::QuadSdf { rect, shape, radii, fill, .. } if rect == sq && fill[3] > 0.0 => Some((shape, radii)),
        _ => None,
    }).expect("squircle button quad");
    assert_eq!(sq_quad, (ShapeKind::Squircle, Radii::uniform(27.0)));
    assert_eq!(hits.hit_test([sq.x + 27.0, sq.y + 27.0]).map(|(_, t, _)| *t), Some(1));
    assert_eq!(hits.hit_test([sq.max_x() - 1.0, sq.y + 1.0]), None);
    let ci_quad = scene.display_list.commands.iter().find_map(|c| match *c {
        DrawCmd::QuadSdf { rect, shape, fill, .. } if rect == ci && fill[3] > 0.0 => Some(shape),
        _ => None,
    }).expect("circle button quad");
    assert_eq!(ci_quad, ShapeKind::Circle);
    assert_eq!(hits.hit_test([ci.x + 20.0, ci.y + 20.0]).map(|(_, t, _)| *t), Some(2));
    assert_eq!(hits.hit_test([ci.x + 1.0, ci.y + 1.0]), None);

    let mut mb = SubtreeBuilder::<crate::LocalHit, u8>::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::default(), ctk_scene::CornerCurve::SQUIRCLE);
    let mut mctx = crate::PaintCtx::from_builder(&mut mb);
    let local_hit = crate::LocalHit::probe(crate::MountId::new(crate::WidgetId::next(), crate::MountGeneration::INITIAL), 7);
    let spec = crate::paint::MountedFocus::Button.control(accesskit::NodeId(7), CursorIcon::Default);
    crate::paint::MountedControl { hit: local_hit, spec, shape: painted.hit_shape() }
        .bind(&mut mctx, 0u8, mounted_rect, Rect::new(0.0, 0.0, 200.0, 200.0))
        .expect("mounted shaped button");
    let mut masm = crate::SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    mb.finish_owned(1, 0u8).splice_into([0.0, 0.0], false, true, &mut masm.splice_target(), |_| 0u8);
    let (_, mhits) = masm.finalize([200.0, 200.0], 1, true, 0, &mut crate::PodDamageTracker::new(), &mut CompositorMotionState::new());
    assert_eq!(mhits.hit_test([mounted_rect.x + 27.0, mounted_rect.y + 27.0]).map(|(_, t, _)| *t), Some(local_hit));
    assert_eq!(mhits.hit_test([mounted_rect.max_x() - 1.0, mounted_rect.y + 1.0]), None);
}

#[test]
fn surface_motion_scope_nests_stickily_and_substitutes_motion_stand_in() {
    use crate::{MotionStandIn, PaintCtx, SubtreeBuilder};
    use ctk_scene::{Color, DrawCmd, Radii, Rect};

    let mut out: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let rect = Rect::new(10.0, 20.0, 120.0, 90.0);
    let mut live_calls = 0usize;
    {
        let mut ctx = PaintCtx::from_builder(&mut out);
        assert!(!ctx.surface_in_motion());
        let settled = ctx.motion_content(
            rect,
            MotionStandIn::Texture { id: 77, uv: [0.0, 0.0, 1.0, 1.0], tint: Color::WHITE },
            |ctx| {
                live_calls += 1;
                ctx.declare(rect).image(88, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
                42u32
            },
        );
        assert_eq!(settled.into_live(), Some(42));
        assert_eq!(live_calls, 1);

        ctx.with_surface_motion(true, |ctx| {
            assert!(ctx.surface_in_motion());
            ctx.with_surface_motion(false, |ctx| {
                assert!(ctx.surface_in_motion());
                let moving = ctx.motion_content(
                    rect,
                    MotionStandIn::Texture { id: 77, uv: [0.0, 0.0, 1.0, 1.0], tint: Color::WHITE },
                    |_| {
                        live_calls += 1;
                        99u32
                    },
                );
                assert!(moving.is_stand_in());
                assert_eq!(moving.into_live(), None);
                let placeholder = ctx.motion_content(
                    rect,
                    MotionStandIn::Placeholder { fill: Color::WHITE, radii: Radii::ZERO },
                    |_| {
                        live_calls += 1;
                        100u32
                    },
                );
                assert!(placeholder.is_stand_in());
            });
            assert!(ctx.surface_in_motion());
        });
        assert!(!ctx.surface_in_motion());
        assert_eq!(live_calls, 1);
    }

    assert!(out.list.commands.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 88, .. })));
    assert!(out.list.commands.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 77, .. })));
    assert!(out.list.commands.iter().any(|c| matches!(c, DrawCmd::QuadSdf { .. })));
}

#[test]
fn capture_displaced_subtree_flags_root_transform_moving() {
    use crate::{PaintCtx, StableTransformPool, SubtreeBuilder, SubtreeSpliceTarget};
    use ctk_scene::{ClipTree, DisplayList, EffectTree, ScrollTree, Size, TransformTree};

    let mut out: SubtreeBuilder<(), ()> = SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    let pool = StableTransformPool::new();
    let root = pool.id_for(1u32);
    out.push_root_transform(root);
    {
        let mut ctx = PaintCtx::from_builder(&mut out);
        ctx.set_root_transform(root);
    }
    let subtree = out.finish_owned(1, ());
    let splice = |moving: bool| {
        let mut transforms = TransformTree::new();
        let mut clips = ClipTree::new();
        let mut effects = EffectTree::new();
        let mut scrolls = ScrollTree::new();
        let mut list = DisplayList::new(Size::new(200.0, 200.0), 1.0);
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = SubtreeSpliceTarget {
            transforms: &mut transforms, clips: &mut clips, effects: &mut effects, damage: &mut Vec::new(),
            scrolls: &mut scrolls, list: &mut list, hits: &mut hits, hit_transforms: &mut Vec::new(), declared_scales: &mut Vec::new(),
            declared_translations: &mut Vec::new(),
            declared_settle_translations: &mut Vec::new(),
            declared_opacities: &mut Vec::new(),
        };
        subtree.splice_into([20.0, 10.0], moving, true, &mut target, |_| ());
        transforms.resolve();
        transforms.is_moving(root)
    };
    assert!(!splice(false));
    assert!(splice(true), "displaced root transform must be flagged moving during capture");
}

#[test]
fn contact_signal_and_press_surface_follow_tactile_press_rules() {
    use crate::{
        BuildInputs, Component, ComponentInput, Components, CompositorMotionState, Curve, GestureOffers,
        Interaction, MouseButton, PaintCtx, PodDamageTracker, PointerEvent, PointerPhase,
        PressStyle, SceneAssembly, TooltipCatalog, Update, WindowShell,
    };
    use ctk_scene::{Color, Rect, TransformTree};

    const MS: u64 = 1_000_000;
    const STYLE: PressStyle = PressStyle {
        depth: 0.97,
        max_inset: 3.0,
        press: Curve::critical_spring(56.0),
        release: Curve::critical_spring(38.0),
    };

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    enum Part { Scroll, Item(u8), PlainTap, Disabled }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Env {
        accept_hold: bool,
        show_item: bool,
        item_disabled: bool,
        version: u32,
    }

    struct PressList {
        seen_pressed_tint: std::cell::Cell<bool>,
    }

    impl Component for PressList {
        type Key = u8;
        type Target = Part;
        type Msg = ();
        type BuildCtx<'a> = Env;
        type EventCtx<'a> = Env;

        fn key(&self) -> u8 { 1 }

        fn gesture_offers(_ctx: &Env, target: &Part, event: &PointerEvent, _rect: Rect) -> crate::LeafOffers {
            match target {
                Part::Scroll => GestureOffers::scroll(contact_gestures::Axis::Vertical).into(),
                Part::Item(0) => (GestureOffers::TAP | GestureOffers::HOLD_DRAG).into(),
                Part::Item(1) => (GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::Both)).into(),
                Part::PlainTap => event.source.is_touch().then_some(GestureOffers::TAP).into(),
                Part::Disabled => GestureOffers::TAP.into(),
                Part::Item(_) => crate::LeafOffers::NONE,
            }
        }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, Part, u8>) {
            let show_item = inputs.read(|e| e.show_item);
            let item_disabled = inputs.read(|e| e.item_disabled);
            let _ = inputs.read(|e| e.version);
            let container = ctx.begin_hit_container(Part::Scroll);
            ctx.hit(Rect::new(0.0, 0.0, 300.0, 300.0), Part::Scroll);
            if show_item {
                let r = Rect::new(20.0, 20.0, 100.0, 100.0);
                let state = ctx.interaction_for_owned(&1, &Part::Item(0), None)
                    .with(Interaction::DISABLED, item_disabled);
                ctx.press_surface(("item", 0u8), r, state, STYLE, |ctx, eff| {
                    self.seen_pressed_tint.set(eff.is_pressed());
                    ctx.declare(r).fill(Color::WHITE).finish();
                });
                ctx.hit(r, Part::Item(0));
            }
            let r1 = Rect::new(140.0, 20.0, 100.0, 100.0);
            let s1 = ctx.interaction_for_owned(&1, &Part::Item(1), None);
            ctx.press_surface(("item", 1u8), r1, s1, STYLE, |ctx, _| {
                ctx.declare(r1).fill(Color::WHITE).finish();
            });
            ctx.hit(r1, Part::Item(1));
            ctx.end_hit_container(container);

            let rp = Rect::new(20.0, 150.0, 80.0, 40.0);
            let sp = ctx.interaction_for_owned(&1, &Part::PlainTap, None);
            ctx.press_surface(("plain", 0u8), rp, sp, STYLE, |ctx, _| {
                ctx.declare(rp).fill(Color::WHITE).finish();
            });
            ctx.hit(rp, Part::PlainTap);

            let rd = Rect::new(140.0, 150.0, 80.0, 40.0);
            let sd = ctx.interaction_for_owned(&1, &Part::Disabled, None).with(Interaction::DISABLED, true);
            ctx.press_surface(("disabled", 0u8), rd, sd, STYLE, |ctx, _| {
                ctx.declare(rd).fill(Color::WHITE).finish();
            });
            ctx.hit(rd, Part::Disabled);
            ctx.set_base_rect(Rect::new(0.0, 0.0, 300.0, 300.0), false);
        }

        fn handle(
            &mut self, ctx: &mut Env, _hit: Option<&crate::RoutedHit<Part, u8>>, _rect: Rect,
            input: ComponentInput<'_, Part, u8>,
        ) -> Update<()> {
            match input {
                ComponentInput::Pointer(ev, _) => crate::button_pointer_update(ev, Update::consumed),
                ComponentInput::LongPress(_) if ctx.accept_hold => Update::consumed(),
                _ => Update::ignored(),
            }
        }
    }

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(PressList { seen_pressed_tint: std::cell::Cell::new(false) });
    let mut shell: WindowShell<(), (), Part, u8> = WindowShell::new(0, 0, [Part::Scroll; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut env = Env { accept_hold: false, show_item: true, item_disabled: false, version: 0 };
    let mut damage = PodDamageTracker::new();
    let mut ui_motion = CompositorMotionState::new();
    let mut comp_motion = CompositorMotionState::new();
    let vp = [300.0, 300.0];

    let build = |comps: &mut Components<PressList>, env: &Env, damage: &mut PodDamageTracker, ui_motion: &mut CompositorMotionState, now_ns: u64, force_rebuild: bool| {
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(env, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| force_rebuild, |_, _, _| {});
        assembly.finalize(vp, 1, false, now_ns, damage, ui_motion)
    };

    let (rest_scene, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 0, false);
    assert!(rest_scene.display_list.commands.iter().all(|c| c.transform() == ctk_scene::TransformId::ROOT));
    assert!(ui_motion.declared_scales().is_empty());

    let touch = |id, phase, pos, t| PointerEvent::touch(id, phase, pos, vp, t).with_device_ns(t);
    let down = touch(1, PointerPhase::Down, [70.0, 70.0], 10 * MS);
    let out = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| env);
    assert!(out.needs_rebuild);
    assert_eq!(comps.contact(), Some(&(1, Part::Item(0))));
    assert_eq!(comps.pressed(), None, "touch in scroll path keeps PRESSED withheld");

    let (pressed_scene, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 10 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 1);
    assert_eq!(ui_motion.declared_scales()[0].transform, ctk_scene::TransformId::press_slot(0));
    assert!((ui_motion.declared_scales()[0].target - 0.97).abs() < 1e-5);
    assert!(!comps.get(&1).unwrap().seen_pressed_tint.get());

    comp_motion.sync_from(&ui_motion);
    let mut working = pressed_scene.clone();
    comp_motion.apply_and_step(50 * MS, &mut working);
    let comp_scale = comp_motion.live_scale(ui_motion.declared_scales()[0].key).unwrap();
    let ui_scale = comps.press_scale_at(&1, ("item", 0u8), 50 * MS);
    assert!((comp_scale - ui_scale).abs() < 1e-5, "press_scale_at {ui_scale} must match compositor {comp_scale}");

    let up = touch(1, PointerPhase::Up, [70.0, 70.0], 60 * MS);
    let out = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(up.pos, &[], Some(up.source)), &mut shell, up, |_, _| env);
    assert!(out.needs_rebuild);
    assert_eq!(comps.contact(), None);

    let (ret_scene, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 60 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 1, "returning keeps transform slot alive");
    assert_eq!(ui_motion.declared_scales()[0].transform, ctk_scene::TransformId::press_slot(0));
    assert_eq!(ui_motion.declared_scales()[0].target, 1.0);
    comp_motion.sync_from(&ui_motion);
    let mut ret_working = ret_scene.clone();
    comp_motion.apply_and_step(500 * MS, &mut ret_working);
    assert!(!comp_motion.is_active());

    let (settled_scene, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 800 * MS, false);
    assert!(ui_motion.declared_scales().is_empty(), "settled return prunes and rebuilds owner on cache-eligible build");
    assert!(settled_scene.display_list.commands.iter().all(|c| c.transform() == ctk_scene::TransformId::ROOT));
    comp_motion.sync_from(&ui_motion);
    assert!(!comp_motion.is_active());

    let sec = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Down, [70.0, 70.0], vp, 900 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(sec.pos, &[], Some(sec.source)), &mut shell, sec, |_, _| env);
    assert_eq!(comps.contact(), None, "secondary mouse must not set CONTACT");
    let mid = PointerEvent::mouse(MouseButton::Middle, PointerPhase::Down, [70.0, 70.0], vp, 910 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(mid.pos, &[], Some(mid.source)), &mut shell, mid, |_, _| env);
    assert_eq!(comps.contact(), None, "middle mouse must not set CONTACT");

    let _ = { let __ev = touch(2, PointerPhase::Down, [60.0, 170.0], 1000 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), Some(&(1, Part::PlainTap)));
    let _ = { let __ev = touch(2, PointerPhase::Move, [60.0, 210.0], 1010 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), None, "slop past tap clears CONTACT even without drag competitor");
    let _ = { let __ev = touch(2, PointerPhase::Up, [60.0, 210.0], 1020 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };

    let _ = { let __ev = touch(3, PointerPhase::Down, [190.0, 70.0], 1100 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), Some(&(1, Part::Item(1))));
    let _ = { let __ev = touch(3, PointerPhase::Move, [230.0, 70.0], 1110 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), None, "drag winner replay must never re-arm CONTACT");
    let _ = { let __ev = touch(3, PointerPhase::Up, [230.0, 70.0], 1120 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };

    let _ = { let __ev = touch(4, PointerPhase::Down, [70.0, 70.0], 1200 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), Some(&(1, Part::Item(0))));
    let _ = { let __ev = touch(5, PointerPhase::Down, [180.0, 70.0], 1210 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), None, "second finger clears CONTACT");
    let _ = { let __ev = touch(4, PointerPhase::Cancel, [70.0, 70.0], 1220 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    let _ = { let __ev = touch(5, PointerPhase::Cancel, [180.0, 70.0], 1220 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };

    let _ = { let __ev = touch(6, PointerPhase::Down, [70.0, 70.0], 1300 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    let tip = crate::DefaultTheme::dark().tooltip_style(crate::DefaultClass, crate::SurfaceTone::Opaque);
    let _ = crate::dispatch_timers(&mut comps, &mut shell, 1300 * MS + crate::LONG_PRESS_NS + MS, &tip, |_| env);
    assert_eq!(comps.contact(), Some(&(1, Part::Item(0))), "declined hold keeps CONTACT");
    let _ = { let __ev = touch(6, PointerPhase::Cancel, [70.0, 70.0], 2000 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    assert_eq!(comps.contact(), None);

    env.accept_hold = true;
    let _ = { let __ev = touch(7, PointerPhase::Down, [70.0, 70.0], 2100 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    let _ = crate::dispatch_timers(&mut comps, &mut shell, 2100 * MS + crate::LONG_PRESS_NS + MS, &tip, |_| env);
    assert_eq!(comps.contact(), None, "accepted hold clears CONTACT");
    let _ = { let __ev = touch(7, PointerPhase::Cancel, [70.0, 70.0], 2700 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };

    let _ = { let __ev = touch(8, PointerPhase::Down, [180.0, 170.0], 2800 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2800 * MS, false);
    assert!(ui_motion.declared_scales().is_empty(), "disabled item never shrinks");
    let _ = { let __ev = touch(8, PointerPhase::Up, [180.0, 170.0], 2810 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };

    let _ = { let __ev = touch(9, PointerPhase::Down, [70.0, 70.0], 2900 * MS); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| env) };
    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2900 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 1, "normal motion emits scale transform before toggle");
    comps.set_reduced_motion(true);
    let (rm_scene, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2905 * MS, false);
    assert!(ui_motion.declared_scales().is_empty(), "toggling reduced motion mid-press drops scale transform");
    assert!(rm_scene.display_list.commands.iter().all(|c| c.transform() == ctk_scene::TransformId::ROOT));
    assert!(comps.get(&1).unwrap().seen_pressed_tint.get(), "reduced motion turns contact into PRESSED tint");
    assert_eq!(comps.press_scale_at(&1, ("item", 0u8), 2950 * MS), 1.0);

    env.show_item = false;
    let (_, next_hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2910 * MS, true);
    comps.reconcile_long_press_target(&next_hits);
    assert_eq!(comps.contact(), None, "removing pressed target clears CONTACT");
    let _ = hits;
}

#[test]
fn fixed_press_slots_isolate_new_stable_transforms_preserve_nested_children_and_cap_without_eviction() {
    use crate::{
        BuildInputs, Component, ComponentInput, Components, CompositorMotionState, Curve, Interaction,
        MouseButton, PaintCtx, PodDamageTracker, PointerEvent, PointerPhase, PressStyle,
        SceneAssembly, StableTransformPool, Update, WindowShell,
    };
    use ctk_scene::{Color, Rect, TransformId};

    const MS: u64 = 1_000_000;
    const STYLE: PressStyle = PressStyle {
        depth: 0.97,
        max_inset: 3.0,
        press: Curve::critical_spring(56.0),
        release: Curve::critical_spring(38.0),
    };

    struct Env {
        open_drawer: bool,
        batch_press: usize,
    }

    struct NestedHost {
        pool: StableTransformPool<u8>,
    }
    impl Component for NestedHost {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = Env;
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, u8, u8>) {
            let open_drawer = inputs.read(|e| e.open_drawer);
            let batch_press = inputs.read(|e| e.batch_press);
            let pool = &self.pool;
            if batch_press > 0 {
                for i in 0..batch_press {
                    let r = Rect::new(i as f32 * 10.0, 0.0, 40.0, 40.0);
                    ctx.press_surface(("slot", i as u32), r, Interaction::CONTACT, STYLE, |ctx, _| {
                        ctx.declare(r).fill(Color::WHITE).finish();
                    });
                }
                return;
            }
            let parent_tx = ctx.alloc_transform(pool, 1, [100.0, 0.0], [1.0, 1.0]);
            ctx.with_transform(parent_tx, |ctx| {
                let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
                let state = ctx.interaction_for_owned(&1, &1, None);
                ctx.press_surface("tile", tile, state, STYLE, |ctx, _| {
                    ctx.declare(tile).fill(Color::WHITE).finish();
                    let icon_tx = ctx.alloc_transform(pool, 2, [10.0, 0.0], [1.0, 1.0]);
                    ctx.with_transform(icon_tx, |ctx| {
                        ctx.declare(Rect::new(0.0, 0.0, 20.0, 20.0)).fill(Color::WHITE).finish();
                    });
                });
                ctx.hit(Rect::new(100.0, 0.0, 100.0, 100.0), 1);
            });
            if open_drawer {
                let drawer_tx = ctx.alloc_transform(pool, 3, [200.0, 10.0], [1.0, 1.0]);
                ctx.with_transform(drawer_tx, |ctx| {
                    ctx.declare(Rect::new(0.0, 0.0, 50.0, 50.0)).fill(Color::WHITE).finish();
                });
            }
        }

        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect,
            input: ComponentInput<'_, u8, u8>,
        ) -> Update<()> {
            match input {
                ComponentInput::Pointer(ev, _) => crate::button_pointer_update(ev, Update::consumed),
                _ => Update::ignored(),
            }
        }
    }

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(NestedHost { pool: StableTransformPool::new() });
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut env = Env { open_drawer: false, batch_press: 0 };
    let mut damage = PodDamageTracker::new();
    let mut ui_motion = CompositorMotionState::new();
    let vp = [400.0, 200.0];

    let build = |comps: &mut Components<NestedHost>, env: &Env, damage: &mut PodDamageTracker, ui_motion: &mut CompositorMotionState, now_ns: u64| {
        let tree = comps.get(&1).unwrap().pool.build_tree();
        let mut assembly = SceneAssembly::new(tree, vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(env, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
        assembly.finalize(vp, 1, false, now_ns, damage, ui_motion)
    };

    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 0);
    let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [150.0, 50.0], vp, 10 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| ());
    let (pressed, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 10 * MS);

    let icon_bounds = pressed.display_list.commands[1].world_bounds(&pressed.transforms);
    let expected_x = 100.0 + 50.0 * (1.0 - 0.97) + 10.0 * 0.97;
    assert!((icon_bounds.x - expected_x).abs() < 1e-3, "nested child must keep parent offset and press scale: {icon_bounds:?}");
    assert!((icon_bounds.width - 20.0 * 0.97).abs() < 1e-3);

    let up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [150.0, 50.0], vp, 30 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(up.pos, &[], Some(up.source)), &mut shell, up, |_, _| ());
    env.open_drawer = true;
    let (with_drawer, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 30 * MS);

    let press_tx = ui_motion.declared_scales()[0].transform;
    let drawer_tx = comps.get(&1).unwrap().pool.lookup(&3).unwrap();
    assert_eq!(press_tx, TransformId::press_slot(0));
    assert_ne!(drawer_tx, press_tx);
    assert_eq!(with_drawer.transforms.world_offset(drawer_tx), [200.0, 10.0]);
    assert_eq!(with_drawer.transforms.world_scale(drawer_tx), [1.0, 1.0]);

    env.batch_press = ctk_scene::PRESS_TRANSFORM_SLOTS + 1;
    let (capped, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 900 * MS);
    assert_eq!(ui_motion.declared_scales().len(), ctk_scene::PRESS_TRANSFORM_SLOTS);
    assert_eq!(capped.display_list.commands[ctk_scene::PRESS_TRANSFORM_SLOTS].transform(), TransformId::ROOT);

    let standalone = SceneAssembly::standalone(vp, 1.0, ctk_scene::CornerCurve::SQUIRCLE, |ctx| {
        let r = Rect::new(0.0, 0.0, 40.0, 40.0);
        ctx.press_surface("standalone", r, Interaction::CONTACT, STYLE, |ctx, _| {
            ctx.declare(r).fill(Color::WHITE).finish();
        });
    });
    assert_eq!(standalone.display_list.commands[0].transform(), TransformId::ROOT);
}

#[test]
fn press_keys_are_scoped_per_owner_and_reconcile_end_schedules_return_repaint() {
    use crate::{
        BuildInputs, Component, ComponentInput, Components, CompositorMotionState, Curve,
        GestureOffers, MouseButton, PaintCtx, PodDamageTracker, PointerEvent, PointerPhase,
        PressStyle, SceneAssembly, Update, WindowShell,
    };
    use ctk_scene::{Color, Rect, TransformId, TransformTree};

    const MS: u64 = 1_000_000;
    const STYLE: PressStyle = PressStyle {
        depth: 0.97,
        max_inset: 3.0,
        press: Curve::critical_spring(56.0),
        release: Curve::critical_spring(38.0),
    };

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    enum Part { Scroll, Brush }

    #[derive(Clone, Copy)]
    struct Env { has_scroll: bool }

    struct BrushOwner { id: u8, x: f32 }
    impl Component for BrushOwner {
        type Key = u8;
        type Target = Part;
        type Msg = ();
        type BuildCtx<'a> = Env;
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { self.id }

        fn gesture_offers(_: &(), target: &Part, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match target {
                Part::Scroll => GestureOffers::scroll(contact_gestures::Axis::Vertical).into(),
                Part::Brush => GestureOffers::TAP.into(),
            }
        }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, Part, u8>) {
            let has_scroll = inputs.read(|e| e.has_scroll);
            let r = Rect::new(self.x, 10.0, 100.0, 100.0);
            let paint_brush = |ctx: &mut PaintCtx<'_, Part, u8>| {
                let state = ctx.interaction_for_owned(&self.id, &Part::Brush, None);
                ctx.press_surface(("brush", 7u8), r, state, STYLE, |ctx, _| {
                    ctx.declare(r).fill(Color::WHITE).finish();
                });
                ctx.hit(r, Part::Brush);
            };
            if self.id == 1 && has_scroll {
                let c = ctx.begin_hit_container(Part::Scroll);
                ctx.hit(Rect::new(0.0, 0.0, 120.0, 120.0), Part::Scroll);
                paint_brush(ctx);
                ctx.end_hit_container(c);
            } else {
                paint_brush(ctx);
            }
        }

        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<Part, u8>>, _: Rect,
            input: ComponentInput<'_, Part, u8>,
        ) -> Update<()> {
            match input {
                ComponentInput::Pointer(ev, _) => crate::button_pointer_update(ev, Update::consumed),
                _ => Update::ignored(),
            }
        }
    }

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(BrushOwner { id: 1, x: 10.0 });
    comps.push(BrushOwner { id: 2, x: 140.0 });
    let mut shell: WindowShell<(), (), Part, u8> = WindowShell::new(0, 0, [Part::Scroll; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut env = Env { has_scroll: false };
    let mut damage = PodDamageTracker::new();
    let mut ui_motion = CompositorMotionState::new();
    let vp = [300.0, 140.0];

    let build = |comps: &mut Components<BrushOwner>, env: &Env, damage: &mut PodDamageTracker, ui_motion: &mut CompositorMotionState, now_ns: u64, force: bool| {
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(env, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| force, |_, _, _| {});
        assembly.finalize(vp, 1, false, now_ns, damage, ui_motion)
    };

    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 0, false);
    let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [50.0, 50.0], vp, 10 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| ());
    let (s1, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 10 * MS, true);
    let (s2, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 50 * MS, true);
    assert_eq!(ui_motion.declared_scales().len(), 1);
    assert_eq!(s1.display_list.commands[1].transform(), TransformId::ROOT);
    assert_eq!(s2.display_list.commands[1].transform(), TransformId::ROOT);
    assert!(comps.press_scale_at(&1, ("brush", 7u8), 50 * MS) < 0.99);
    assert_eq!(comps.press_scale_at(&2, ("brush", 7u8), 50 * MS), 1.0);
    let up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [50.0, 50.0], vp, 60 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(up.pos, &[], Some(up.source)), &mut shell, up, |_, _| ());
    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 900 * MS, false);

    env.has_scroll = true;
    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 910 * MS, true);
    let tdown = PointerEvent::touch(1, PointerPhase::Down, [50.0, 50.0], vp, 920 * MS).with_device_ns(920 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(tdown.pos, &[], Some(tdown.source)), &mut shell, tdown, |_, _| ());
    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 920 * MS, false);
    assert!((ui_motion.declared_scales()[0].target - 0.97).abs() < 1e-5);

    env.has_scroll = false;
    let (_, next_hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 940 * MS, true);
    comps.reconcile_long_press_target(&next_hits);
    assert_eq!(comps.contact(), None);
    assert!(comps.has_active_transitions(), "reconcile ending contact must schedule one repaint");

    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 945 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 1);
    assert_eq!(ui_motion.declared_scales()[0].target, 1.0, "scheduled repaint must emit return target");
    assert!(!comps.has_active_transitions(), "scheduled repaint flag must clear after one build");

    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2000 * MS, false);
    assert!(ui_motion.declared_scales().is_empty());
    let left_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [50.0, 50.0], vp, 2010 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(left_down.pos, &[], Some(left_down.source)), &mut shell, left_down, |_, _| ());
    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2010 * MS, false);
    let left_up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [50.0, 50.0], vp, 2030 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(left_up.pos, &[], Some(left_up.source)), &mut shell, left_up, |_, _| ());
    let (_, hits) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2030 * MS, false);
    let left_slot = ui_motion.declared_scales()[0].transform;

    comps.sync_transition_theme(1);
    let right_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [180.0, 50.0], vp, 2040 * MS);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(right_down.pos, &[], Some(right_down.source)), &mut shell, right_down, |_, _| ());
    let (_, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2040 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 2, "theme change must preserve returning slot");
    assert_ne!(ui_motion.declared_scales()[0].transform, ui_motion.declared_scales()[1].transform);
    assert_eq!(ui_motion.declared_scales()[0].transform, left_slot);

    let (settled, _) = build(&mut comps, &env, &mut damage, &mut ui_motion, 2900 * MS, false);
    assert_eq!(ui_motion.declared_scales().len(), 1, "returning owner is still found and pruned after theme change");
    assert_ne!(ui_motion.declared_scales()[0].transform, left_slot);
    assert_eq!(settled.display_list.commands[0].transform(), TransformId::ROOT);
}

#[test]
fn fixed_capture_cursor_policy_applies_to_hovering_sources_only() {
    let mut shell: crate::WindowShell<&str, u32, ToyTarget, ToyKey> = crate::WindowShell::new(
        ToyKey::Button, ToyKey::Slider, [ToyTarget::ButtonHit(1), ToyTarget::ButtonHit(2), ToyTarget::ButtonHit(3)], ctk_scene::CornerCurve::SQUIRCLE);
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let pen = PointerSource::Pen { tool_id: 1 };
    let touch = PointerSource::Touch { id: 1 };

    let mut disp = InputDispatcher::new();
    let (_, tr) = disp.dispatch_pointer(
        &PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [100.0, 100.0], 0),
        Some(ToyKey::Button),
        false,
        |_, _, _| Update::<()>::consumed().with_capture_cursor(CursorIcon::Grabbing),
    );
    assert_eq!(tr, crate::CaptureTransition::Started(mouse, crate::CaptureCursorPolicy::Fixed(CursorIcon::Grabbing)));

    let mut out = crate::WindowOutcome::<ToyMsg>::default();
    shell.apply_capture_transition(tr, Some(CursorIcon::Default), &mut out);
    assert!(out.cursor_changed);
    assert_eq!(shell.desired_cursor(), CursorIcon::Grabbing);
    shell.apply_capture_transition(crate::CaptureTransition::Released(mouse), None, &mut out);
    assert_eq!(shell.desired_cursor(), CursorIcon::Default);

    shell.apply_capture_transition(
        crate::CaptureTransition::Started(pen, crate::CaptureCursorPolicy::Fixed(CursorIcon::Grabbing)),
        Some(CursorIcon::Default),
        &mut out,
    );
    assert_eq!(shell.desired_cursor(), CursorIcon::Grabbing);
    shell.apply_capture_transition(crate::CaptureTransition::Cancelled(pen), None, &mut out);
    assert_eq!(shell.desired_cursor(), CursorIcon::Default);

    shell.apply_capture_transition(
        crate::CaptureTransition::Started(touch, crate::CaptureCursorPolicy::Fixed(CursorIcon::Grabbing)),
        None,
        &mut out,
    );
    assert_eq!(shell.desired_cursor(), CursorIcon::Default);
}

#[test]
fn hit_touch_only_and_hit_non_touch_survive_retained_splicing() {
    let mut b = SubtreeBuilder::<u8, u8>::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::default(), ctk_scene::CornerCurve::SQUIRCLE);
    {
        let mut ctx = crate::PaintCtx::from_builder(&mut b);
        ctx.hit_touch_only(Rect::new(0.0, 40.0, 48.0, 48.0), 1);
        ctx.hit_non_touch(Rect::new(0.0, 54.0, 20.0, 20.0), 2);
    }
    let mut asm = crate::SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    b.finish_owned(1, 0u8).splice_into([0.0, 0.0], false, true, &mut asm.splice_target(), |_| 0u8);
    let (scene, hits) = asm.finalize([200.0, 200.0], 1, true, 0, &mut crate::PodDamageTracker::new(), &mut CompositorMotionState::new());

    let halo_only = [36.0, 64.0];
    let thumb = [10.0, 64.0];
    let touch = PointerSource::Touch { id: 1 };
    let pen = PointerSource::Pen { tool_id: 1 };
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };

    assert!(scene.hit_regions.opaque_at_for(halo_only, true));
    assert!(!scene.hit_regions.opaque_at_for(halo_only, false));
    assert_eq!(hits.hit_test_owned_for(halo_only, touch).map(|(_, _, t, _)| *t), Some(1));
    assert_eq!(hits.hit_test_owned_for(halo_only, pen), None);
    assert_eq!(hits.hit_test_owned_for(halo_only, mouse), None);
    assert_eq!(hits.hit_and_cursor(halo_only, &[], Some(touch)).map(|(h, _, _)| h.target), Some(1));
    assert_eq!(hits.hit_and_cursor(halo_only, &[], Some(pen)), None);

    assert!(scene.hit_regions.opaque_at_for(thumb, true));
    assert!(scene.hit_regions.opaque_at_for(thumb, false));
    assert_eq!(hits.hit_test_owned_for(thumb, touch).map(|(_, _, t, _)| *t), Some(1));
    assert_eq!(hits.hit_test_owned_for(thumb, pen).map(|(_, _, t, _)| *t), Some(2));
    assert_eq!(hits.hit_test_owned_for(thumb, mouse).map(|(_, _, t, _)| *t), Some(2));
}

#[test]
fn page_stack_slide_opacity_fade_and_cached_translation_run_with_zero_rebuilds_and_exact_damage() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;
    use crate::{
        AnimProp, BuildInputs, Component, Components, CompositorMotionState, Curve, DialogPage,
        MotionTokens, PageStack, PageSwipe, PaintCtx, PodDamageTracker, SceneAssembly,
        StableTransformPool, StackLook, Tokens, Transition,
    };
    use ctk_scene::{Color, DrawCmd, Radii, Rect, TransformId, TransformTree};

    const MS: u64 = 1_000_000;
    let viewport = [390.0, 844.0];
    let pane = Rect::new(12.0, 460.0, 366.0, 340.0);
    let badge = Rect::new(115.0, 12.0, 160.0, 28.0);
    let sheet_rect = Rect::new(0.0, 444.0, 390.0, 400.0);

    #[derive(Clone, Copy, PartialEq)]
    struct Env {
        page: u64,
        dir: std::cmp::Ordering,
        fade_epoch: u64,
        sheet_y: f32,
        sibling_rev: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Key { Menu, Badge, Sheet, Sibling }

    enum Comp {
        Menu { pool: StableTransformPool<u64>, builds: Rc<Cell<usize>>, pane: Rect },
        Badge { builds: Rc<Cell<usize>>, rect: Rect },
        Sheet { pool: StableTransformPool<u8>, builds: Rc<Cell<usize>>, rect: Rect },
        Sibling { builds: Rc<Cell<usize>> },
    }

    impl Component for Comp {
        type Key = Key;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = Env;
        type EventCtx<'a> = ();

        fn key(&self) -> Key {
            match self {
                Self::Menu { .. } => Key::Menu,
                Self::Badge { .. } => Key::Badge,
                Self::Sheet { .. } => Key::Sheet,
                Self::Sibling { .. } => Key::Sibling,
            }
        }

        fn translation(&self, ctx: &Env) -> [f32; 2] {
            match self {
                Self::Sheet { .. } => [0.0, ctx.sheet_y],
                _ => [0.0, 0.0],
            }
        }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, Key>) {
            match self {
                Self::Menu { pool, builds, pane } => {
                    builds.set(builds.get() + 1);
                    let page = inputs.read(|e| e.page);
                    let dir = inputs.read(|e| e.dir);
                    out.set_base_rect(*pane, false);
                    let stack = PageStack {
                        stack: 42,
                        page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                        swipe: PageSwipe::Rest,
                        look: StackLook::Slide { vertical: false, radii: Radii::ZERO },
                        pool,
                        key: |k| k,
                    };
                    stack.paint(out, &MotionTokens::DEFAULT, *pane, |ctx, _| {
                        let fill = if page == 1 { Color::rgba(0.2, 0.4, 0.8, 1.0) } else { Color::rgba(0.8, 0.3, 0.2, 1.0) };
                        ctx.declare(*pane).fill(fill).finish();
                    });
                }
                Self::Badge { builds, rect } => {
                    builds.set(builds.get() + 1);
                    let fade_epoch = inputs.read(|e| e.fade_epoch);
                    out.set_base_rect(*rect, false);
                    if fade_epoch > 0 {
                        let effect = out.alloc_effect(1.0);
                        out.animate_opacity(
                            "name-bar",
                            effect,
                            1.0,
                            0.0,
                            *rect,
                            Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_millis(160)),
                        );
                        out.with_effect(effect, |ctx| {
                            ctx.declare(*rect).fill(Color::WHITE).finish();
                        });
                    } else {
                        out.declare(*rect).fill(Color::WHITE).finish();
                    }
                }
                Self::Sheet { pool, builds, rect } => {
                    builds.set(builds.get() + 1);
                    let root = pool.id_for(1);
                    out.set_root_transform(root);
                    out.set_base_rect(*rect, false);
                    out.with_transform(root, |ctx| {
                        ctx.declare(*rect).fill(Color::rgba(0.1, 0.1, 0.1, 1.0)).finish();
                    });
                }
                Self::Sibling { builds } => {
                    builds.set(builds.get() + 1);
                    let rev = inputs.read(|e| e.sibling_rev);
                    let r = Rect::new(4.0, 4.0, 20.0, 20.0);
                    out.set_base_rect(r, false);
                    out.declare(r).fill(Color::rgba(0.1 * rev as f32, 0.5, 0.5, 1.0)).finish();
                }
            }
        }
    }

    let menu_builds = Rc::new(Cell::new(0));
    let badge_builds = Rc::new(Cell::new(0));
    let sheet_builds = Rc::new(Cell::new(0));
    let sibling_builds = Rc::new(Cell::new(0));

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(Comp::Menu { pool: StableTransformPool::new(), builds: menu_builds.clone(), pane });
    comps.push(Comp::Badge { builds: badge_builds.clone(), rect: badge });
    comps.push(Comp::Sheet { pool: StableTransformPool::new(), builds: sheet_builds.clone(), rect: sheet_rect });
    comps.push(Comp::Sibling { builds: sibling_builds.clone() });

    let elevation = Tokens::dark().elevation;
    let mut damage = PodDamageTracker::new();
    let mut ui_motion = CompositorMotionState::new();
    let mut comp_motion = CompositorMotionState::new();

    let build_frame = |comps: &mut Components<Comp>, damage: &mut PodDamageTracker, ui_motion: &mut CompositorMotionState, comp_motion: &mut CompositorMotionState, env: Env, now_ns: u64, force_full: bool| {
        damage.begin_frame();
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(
            &env,
            (viewport, 1.0),
            now_ns,
            &mut assembly.splice_target(),
            |_| true,
            |comp, subtree, translation| {
                damage.record_subtree(comp.key(), subtree, translation, &elevation, 0.0);
            },
        );
        let (scene, _) = assembly.finalize(viewport, 1, force_full, now_ns, damage, ui_motion);
        comp_motion.sync_from(ui_motion);
        scene
    };

    let mut env = Env { page: 1, dir: std::cmp::Ordering::Equal, fade_epoch: 0, sheet_y: 0.0, sibling_rev: 1 };
    let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 0, true);
    assert_eq!((menu_builds.get(), badge_builds.get(), sheet_builds.get()), (1, 1, 1));

    env.page = 2;
    env.dir = std::cmp::Ordering::Greater;
    let mut scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 1_000 * MS, false);
    assert_eq!(menu_builds.get(), 2);
    assert_eq!(ui_motion.declared_translations().len(), 2);
    assert!(comp_motion.is_active());

    let below_key = crate::hash_key((42u64, "page", 1u64));
    let layer_key = crate::hash_key((42u64, "page", 2u64));
    let mut prev_layer_x = 366.0f32;
    let mut prev_below_x = 0.0f32;
    for step in 1..=12u64 {
        let now = 1_000 * MS + step * 16 * MS;
        let out = comp_motion.apply_and_step(now, &mut scene);
        assert!(out.changed && out.any_active);
        assert_eq!(out.dirty_rects, vec![pane, pane]);
        let lx = comp_motion.live_translation(layer_key).unwrap()[0];
        let bx = comp_motion.live_translation(below_key).unwrap()[0];
        assert!(lx < prev_layer_x && bx < prev_below_x);
        prev_layer_x = lx;
        prev_below_x = bx;
        let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, now, false);
        assert_eq!(menu_builds.get(), 2);
    }
    let settled = comp_motion.apply_and_step(1_250 * MS, &mut scene);
    assert!(settled.changed && !settled.any_active);
    assert_eq!(settled.dirty_rects, vec![pane, pane]);
    assert_eq!(comp_motion.live_translation(layer_key), Some([0.0, 0.0]));
    assert_eq!(comp_motion.live_translation(below_key), Some([-366.0, 0.0]));

    env.sibling_rev = 2;
    let after_sibling = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 1_500 * MS, false);
    assert_eq!(menu_builds.get(), 2);
    assert!(!comp_motion.is_active());
    let layer_tx = ui_motion.declared_translations().iter().find(|d| d.key == layer_key).unwrap().transform;
    let below_tx = ui_motion.declared_translations().iter().find(|d| d.key == below_key).unwrap().transform;
    assert_eq!(after_sibling.transforms.get(layer_tx).unwrap().translation, [0.0, 0.0]);
    assert_eq!(after_sibling.transforms.get(below_tx).unwrap().translation, [-366.0, 0.0]);

    env.page = 1;
    env.dir = std::cmp::Ordering::Less;
    let mut back_scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 2_000 * MS, false);
    assert_eq!(menu_builds.get(), 3);
    assert_eq!(ui_motion.declared_translations().len(), 2);
    let back_mid = comp_motion.apply_and_step(2_080 * MS, &mut back_scene);
    assert!(back_mid.changed && back_mid.any_active);
    assert_eq!(back_mid.dirty_rects, vec![pane, pane]);
    let back_lx = comp_motion.live_translation(below_key).unwrap()[0];
    let back_bx = comp_motion.live_translation(layer_key).unwrap()[0];
    assert!(back_lx < 0.0 && back_lx > -366.0 && back_bx > 0.0 && back_bx < 366.0);
    let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 2_080 * MS, false);
    assert_eq!(menu_builds.get(), 3);
    let back_done = comp_motion.apply_and_step(2_250 * MS, &mut back_scene);
    assert!(back_done.changed && !back_done.any_active);

    env.fade_epoch = 1;
    let mut fade_scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 3_000 * MS, false);
    assert_eq!(badge_builds.get(), 2);
    assert_eq!(ui_motion.declared_opacities().len(), 1);
    let badge_eff = ui_motion.declared_opacities()[0].effect;
    assert!(fade_scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, effect, .. } if *rect == badge && *effect == badge_eff)));
    let fade_mid = comp_motion.apply_and_step(3_080 * MS, &mut fade_scene);
    assert!(fade_mid.changed && fade_mid.any_active);
    assert_eq!(fade_mid.dirty_rects, vec![badge]);
    let mid_op = fade_scene.effects.effective_opacity(badge_eff);
    assert!(mid_op > 0.0 && mid_op < 1.0, "{mid_op}");
    let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 3_080 * MS, false);
    assert_eq!(badge_builds.get(), 2);
    let fade_done = comp_motion.apply_and_step(3_200 * MS, &mut fade_scene);
    assert!(fade_done.changed && !fade_done.any_active);
    assert_eq!(fade_scene.effects.effective_opacity(badge_eff), 0.0);

    env.sheet_y = 300.0;
    let moved_scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 3_300 * MS, false);
    assert_eq!(sheet_builds.get(), 1);
    assert!(!moved_scene.full_redraw);
    let expected_old = elevation.shadow_bounds(sheet_rect, false).intersect(Rect::from_size(viewport));
    let expected_new = elevation.shadow_bounds(sheet_rect.translate(0.0, 300.0), false).intersect(Rect::from_size(viewport));
    assert_eq!(moved_scene.dirty_rects, vec![expected_old, expected_new]);

    ui_motion.set_reduced_motion(true);
    comp_motion.set_reduced_motion(true);
    env.fade_epoch = 2;
    let reduced_scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, env, 4_000 * MS, false);
    assert!(!comp_motion.is_active());
    let reduced_eff = ui_motion.declared_opacities()[0].effect;
    assert_eq!(reduced_scene.effects.effective_opacity(reduced_eff), 0.0);
}

#[test]
fn page_stack_slide_settles_with_a_taller_or_wider_old_page_fully_out_of_a_smaller_pane() {
    use crate::{
        BuildInputs, Component, Components, CompositorMotionState, DialogPage, MotionTokens, PageStack,
        PageSwipe, PaintCtx, PodDamageTracker, SceneAssembly, StableTransformPool, StackLook,
    };
    use ctk_scene::{Color, DrawCmd, Radii, Rect, TransformId, TransformTree};

    const MS: u64 = 1_000_000;
    const VIEWPORT: [f32; 2] = [480.0, 640.0];
    const INKS: [Color; 2] = [Color([0.9, 0.1, 0.1, 1.0]), Color([0.1, 0.2, 0.9, 1.0])];

    struct Pages { pool: StableTransformPool<u64>, vertical: bool }

    impl Component for Pages {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = (u64, f32);
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            let (page, extent) = *inputs.current_frame();
            let pane = if self.vertical { Rect::new(20.0, 40.0, 400.0, extent) } else { Rect::new(20.0, 40.0, extent, 400.0) };
            let stack = PageStack {
                stack: 3, page: DialogPage { key: page, direction: std::cmp::Ordering::Equal, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest, look: StackLook::Slide { vertical: self.vertical, radii: Radii::ZERO }, pool: &self.pool, key: |k| k,
            };
            stack.paint(out, &MotionTokens::DEFAULT, pane, |ctx, _| ctx.declare(pane).fill(INKS[page as usize]).finish());
        }
    }

    let on_screen = |scene: &ctk_scene::SceneTransaction, ink: Color| -> Vec<Rect> {
        scene.display_list.commands.iter().filter_map(|cmd| {
            let DrawCmd::QuadSdf { fill, clip, .. } = cmd else { return None };
            if fill.iter().zip(ink.0).any(|(a, b)| (a - b).abs() > 1e-3) { return None; }
            let bounds = cmd.world_bounds(&scene.transforms);
            let shown = clip.and_then(|id| scene.clips.resolved(id, &scene.transforms)).map_or(bounds, |(clip, _)| clip.intersect(bounds));
            (!shown.is_empty()).then_some(shown)
        }).collect()
    };

    for vertical in [true, false] {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Pages { pool: StableTransformPool::new(), vertical });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();
        let mut build = |comps: &mut Components<Pages>, frame: (u64, f32), now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), VIEWPORT, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&frame, (VIEWPORT, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let scene = assembly.finalize(VIEWPORT, 1, false, now_ns, &mut damage, &mut motion).0;
            let mut compositor = CompositorMotionState::new();
            compositor.sync_from(&motion);
            (scene, compositor)
        };
        let _ = build(&mut comps, (0, 420.0), 0);
        for (switch, (page, extent), old) in [(1000 * MS, (1, 180.0), 0usize), (2000 * MS, (0, 420.0), 1)] {
            let (mut shown, mut compositor) = build(&mut comps, (page, extent), switch);
            assert!(compositor.is_active(), "vertical {vertical}: page {page} slides on the compositor");
            let _ = compositor.apply_and_step(switch + 1000 * MS, &mut shown);
            assert!(!compositor.is_active());
            assert_eq!(on_screen(&shown, INKS[old]), Vec::<Rect>::new(),
                "vertical {vertical}: once the slide to page {page} settles without a rebuild, no part of page {old} stays inside the {extent} px pane");
            assert_eq!(on_screen(&shown, INKS[page as usize]).len(), 1, "vertical {vertical}: page {page} is in place");
        }
    }
}

#[test]
fn page_stack_reversal_and_triple_navigation_keep_page_identity_after_compositor_sync() {
    use crate::{
        BuildInputs, Component, Components, CompositorMotionState, DialogPage, MotionTokens, PageStack,
        PageSwipe, PaintCtx, PodDamageTracker, SceneAssembly, StableTransformPool, StackLook,
    };
    use ctk_scene::{Color, DrawCmd, Radii, Rect, TransformId, TransformTree};

    const MS: u64 = 1_000_000;
    const VIEWPORT: [f32; 2] = [411.0, 891.0];
    const PANE: Rect = Rect::new(8.0, 40.0, 395.0, 400.0);
    const INKS: [Color; 3] = [
        Color([0.9, 0.1, 0.1, 1.0]),
        Color([0.1, 0.2, 0.9, 1.0]),
        Color([0.1, 0.8, 0.2, 1.0]),
    ];

    struct Pages { pool: StableTransformPool<u64> }

    impl Component for Pages {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = (u64, std::cmp::Ordering);
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            let (page, direction) = *inputs.current_frame();
            let stack = PageStack {
                stack: 19,
                page: DialogPage { key: page, direction, transform: TransformId::ROOT },
                swipe: PageSwipe::Rest,
                look: StackLook::Slide { vertical: false, radii: Radii::ZERO },
                pool: &self.pool,
                key: |k| k,
            };
            stack.paint(out, &MotionTokens::DEFAULT, PANE, |ctx, _| {
                ctx.declare(PANE).fill(INKS[page as usize]).finish();
            });
        }
    }

    let page_x = |scene: &ctk_scene::SceneTransaction, idx: usize| -> Option<f32> {
        let ink = INKS[idx];
        scene.display_list.commands.iter().find_map(|cmd| {
            let DrawCmd::QuadSdf { fill, .. } = cmd else { return None };
            if fill.iter().zip(ink.0).any(|(a, b)| (a - b).abs() > 1e-3) { return None; }
            Some(cmd.world_bounds(&scene.transforms).x - PANE.x)
        })
    };

    let visible_width = |scene: &ctk_scene::SceneTransaction, idx: usize| -> f32 {
        let ink = INKS[idx];
        scene.display_list.commands.iter().find_map(|cmd| {
            let DrawCmd::QuadSdf { fill, clip, .. } = cmd else { return None };
            if fill.iter().zip(ink.0).any(|(a, b)| (a - b).abs() > 1e-3) { return None; }
            let bounds = cmd.world_bounds(&scene.transforms);
            let shown = clip.and_then(|id| scene.clips.resolved(id, &scene.transforms)).map_or(bounds, |(c, _)| c.intersect(bounds));
            Some(shown.width)
        }).unwrap_or(0.0)
    };

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(Pages { pool: StableTransformPool::new() });
    let mut damage = PodDamageTracker::new();
    let mut motion = CompositorMotionState::new();
    let mut compositor = CompositorMotionState::new();
    let mut seq = 0u64;
    let mut build = |comps: &mut Components<Pages>, compositor: &mut CompositorMotionState, frame: (u64, std::cmp::Ordering), now_ns: u64| {
        seq += 1;
        let mut assembly = SceneAssembly::new(TransformTree::new(), VIEWPORT, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(&frame, (VIEWPORT, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
        let mut scene = assembly.finalize(VIEWPORT, seq, false, now_ns, &mut damage, &mut motion).0;
        compositor.sync_from(&motion);
        let _ = compositor.apply_and_step(now_ns, &mut scene);
        scene
    };

    let _ = build(&mut comps, &mut compositor, (0, std::cmp::Ordering::Equal), 0);
    let mut opening = build(&mut comps, &mut compositor, (1, std::cmp::Ordering::Greater), 10 * MS);
    let _ = compositor.apply_and_step(90 * MS, &mut opening);
    let win_before = page_x(&opening, 1).expect("Window visible at 80ms");
    let main_before = page_x(&opening, 0).expect("Main visible at 80ms");
    assert!(win_before > 10.0 && win_before < 385.0 && main_before < -10.0 && main_before > -385.0);

    let mut reversed = build(&mut comps, &mut compositor, (0, std::cmp::Ordering::Less), 90 * MS);
    let win_after = page_x(&reversed, 1).expect("Window stays present after Back sync");
    let main_after = page_x(&reversed, 0).expect("Main stays present after Back sync");
    assert!((win_after - win_before).abs() < 2.0, "Window must not jump on reversal after compositor sync: {win_before} -> {win_after}");
    assert!((main_after - main_before).abs() < 2.0, "Main must not jump on reversal after compositor sync: {main_before} -> {main_after}");
    let _ = compositor.apply_and_step(140 * MS, &mut reversed);
    assert!(page_x(&reversed, 1).unwrap() > win_after && page_x(&reversed, 0).unwrap() > main_after);
    let _ = compositor.apply_and_step(600 * MS, &mut reversed);
    let _ = build(&mut comps, &mut compositor, (0, std::cmp::Ordering::Less), 600 * MS);

    let mut edit = build(&mut comps, &mut compositor, (1, std::cmp::Ordering::Greater), 700 * MS);
    let _ = compositor.apply_and_step(754 * MS, &mut edit);
    let main_vis_before = visible_width(&edit, 0);
    let edit_x_before = page_x(&edit, 1).expect("Edit at 54ms");
    assert!(main_vis_before > 80.0, "Main still substantially visible at 54ms: {main_vis_before}");

    let mut child = build(&mut comps, &mut compositor, (2, std::cmp::Ordering::Greater), 754 * MS);
    let main_vis_after = visible_width(&child, 0);
    let edit_x_after = page_x(&child, 1).expect("Edit stays present on triple nav");
    let child_x_after = page_x(&child, 2).expect("Child enters on triple nav");
    assert!((main_vis_after - main_vis_before).abs() < 2.0, "Main must not be discarded at 54ms: {main_vis_before} -> {main_vis_after}");
    assert!((edit_x_after - edit_x_before).abs() < 2.0, "Edit must not shift by a drawer width: {edit_x_before} -> {edit_x_after}");
    assert!(((child_x_after - edit_x_after) - PANE.width).abs() < 2.0, "Child joins edge-to-edge behind Edit: {edit_x_after} vs {child_x_after}");
    let _ = compositor.apply_and_step(1400 * MS, &mut child);
    assert_eq!(visible_width(&child, 0), 0.0);
    assert_eq!(visible_width(&child, 1), 0.0);
    assert!((page_x(&child, 2).unwrap() - 0.0).abs() < 0.5);
}

#[test]
fn page_stack_swipe_back_settle_runs_with_zero_rebuilds_and_exact_pane_damage() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use crate::{
        BuildInputs, Component, Components, CompositorMotionState, DialogPage, MotionTokens,
        PageStack, PageSwipeTrack, PaintCtx, PodDamageTracker, PointerEvent, PointerPhase,
        PointerSource, SceneAssembly, SettleSpec, StableTransformPool, StackLook, SwipeStep,
        Tokens,
    };
    use ctk_scene::{Color, Radii, Rect, TransformId, TransformTree};

    const MS: u64 = 1_000_000;
    let viewport = [390.0, 844.0];
    let pane = Rect::new(12.0, 460.0, 366.0, 340.0);

    struct Env {
        page: u64,
        dir: std::cmp::Ordering,
        rtl: bool,
        now_ns: u64,
        track: RefCell<PageSwipeTrack<u64>>,
    }

    struct MenuComp {
        pool: Rc<StableTransformPool<u64>>,
        builds: Rc<Cell<usize>>,
        pane: Rect,
    }

    impl Component for MenuComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = Env;
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn live_scalar(&self, ctx: &Env, key: u64) -> Option<f32> {
            (key == 77).then(|| ctx.track.borrow().sample(ctx.now_ns))
        }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            self.builds.set(self.builds.get() + 1);
            let page = inputs.read(|e| e.page);
            let dir = inputs.read(|e| e.dir);
            let rtl = inputs.read(|e| e.rtl);
            let _swipe_key = inputs.read(|e| e.track.borrow().reuse_key(e.now_ns));
            inputs.publish((out, &mut *self, page, dir, rtl), |env, (out, this, page, dir, rtl)| {
                let swipe = env.track.borrow().page_swipe_with_rtl(&page, rtl);
                out.set_base_rect(this.pane, false);
                let stack = PageStack {
                    stack: 77,
                    page: DialogPage { key: page, direction: dir, transform: TransformId::ROOT },
                    swipe,
                    look: StackLook::Slide { vertical: false, radii: Radii::ZERO },
                    pool: &this.pool,
                    key: |k| k,
                };
                stack.paint(out, &MotionTokens::DEFAULT, this.pane, |ctx, _| {
                    let fill = if page == 1 { Color::rgba(0.2, 0.4, 0.8, 1.0) } else { Color::rgba(0.8, 0.3, 0.2, 1.0) };
                    ctx.declare(this.pane).fill(fill).finish();
                });
            });
        }
    }

    let builds = Rc::new(Cell::new(0));
    let pool = Rc::new(StableTransformPool::<u64>::new());
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(MenuComp { pool: pool.clone(), builds: builds.clone(), pane });
    let elevation = Tokens::dark().elevation;
    let mut damage = PodDamageTracker::new();
    let mut ui_motion = CompositorMotionState::new();
    let mut comp_motion = CompositorMotionState::new();
    let motion_tokens = MotionTokens::DEFAULT;
    let spec = SettleSpec::stops(vec![0.0, pane.width], motion_tokens.navigation, 300.0);

    let build_frame = |comps: &mut Components<MenuComp>, damage: &mut PodDamageTracker, ui_motion: &mut CompositorMotionState, comp_motion: &mut CompositorMotionState, env: &Env, force_full: bool| {
        damage.begin_frame();
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(
            env,
            (viewport, 1.0),
            env.now_ns,
            &mut assembly.splice_target(),
            |_| true,
            |comp, subtree, translation| {
                damage.record_subtree(comp.key(), subtree, translation, &elevation, 0.0);
            },
        );
        let (scene, _) = assembly.finalize(viewport, 1, force_full, env.now_ns, damage, ui_motion);
        comp_motion.sync_from(ui_motion);
        scene
    };

    for (pass, (rtl, release_frames)) in [(false, 4u64), (true, 4), (false, 5), (true, 5)].into_iter().enumerate() {
        let base_t = pass as u64 * 5_000 * MS;
        let mut env = Env {
            page: 1,
            dir: std::cmp::Ordering::Equal,
            rtl,
            now_ns: base_t,
            track: RefCell::new(PageSwipeTrack::new()),
        };
        let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, true);
        env.page = 2;
        env.dir = std::cmp::Ordering::Greater;
        env.now_ns = base_t + 500 * MS;
        let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, false);

        let sign = if rtl { -1.0 } else { 1.0 };
        let start_x = if rtl { 340.0 } else { 40.0 };
        let t0 = base_t + 1_000 * MS;
        let page2_key = crate::hash_key((77u64, "page", 2u64));
        let page1_key = crate::hash_key((77u64, "page", 1u64));
        env.track.borrow_mut().press(2, start_x, sign, t0, t0);
        let mut builds_during_hold = None;
        for (step, delta) in [(1u64, 40.0_f32), (2u64, 190.0_f32)] {
            let now = t0 + step * 16 * MS;
            let x = start_x + sign * delta;
            let mv = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Move, [x, 550.0], viewport, now).with_device_ns(now);
            assert_eq!(env.track.borrow_mut().pointer(&spec, &mv, x, false), SwipeStep::Moved);
            env.now_ns = now;
            let held = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, false);
            let layer_tx = pool.id_for(page2_key);
            let below_tx = pool.id_for(page1_key);
            let lx = held.transforms.get(layer_tx).unwrap().translation[0];
            let bx = held.transforms.get(below_tx).unwrap().translation[0];
            assert!((lx - sign * delta).abs() < 1e-2, "held layer at {delta}: {lx}");
            assert!((bx - sign * (delta - pane.width)).abs() < 1e-2, "held below at {delta}: {bx}");
            assert!(!held.full_redraw);
            assert!(held.dirty_rects.iter().any(|r| r.x <= pane.x + 1e-3 && r.y <= pane.y + 1e-3 && r.max_x() >= pane.max_x() - 1e-3 && r.max_y() >= pane.max_y() - 1e-3));
            match builds_during_hold {
                None => builds_during_hold = Some(builds.get()),
                Some(expected) => assert_eq!(builds.get(), expected),
            }
        }
        let still_ns = t0 + 3 * 16 * MS;
        env.now_ns = still_ns;
        let still = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, false);
        assert_eq!(builds.get(), builds_during_hold.unwrap());
        assert!((still.transforms.get(pool.id_for(page2_key)).unwrap().translation[0] - sign * 190.0).abs() < 1e-2);
        assert!(still.dirty_rects.is_empty());

        let release_ns = t0 + release_frames * 16 * MS;
        let release_x = start_x + sign * 200.0;
        let up = PointerEvent::from_source(PointerSource::Touch { id: 1 }, PointerPhase::Up, [release_x, 550.0], viewport, release_ns).with_device_ns(release_ns);
        assert_eq!(env.track.borrow_mut().pointer(&spec, &up, release_x, false), SwipeStep::Released { target: pane.width, index: 1 });
        env.page = 1;
        env.dir = std::cmp::Ordering::Less;
        env.now_ns = release_ns;
        let mut scene = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, false);
        let builds_at_release = builds.get();
        assert_eq!(ui_motion.declared_settle_translations().len(), 2);
        assert!(comp_motion.is_active());

        let mut prev_layer = comp_motion.apply_and_step(release_ns, &mut scene);
        assert!(prev_layer.changed && prev_layer.any_active);
        assert_eq!(prev_layer.dirty_rects, vec![pane, pane]);
        let mut last_lx = comp_motion.live_translation(page1_key).unwrap()[0];
        let mut last_bx = comp_motion.live_translation(page2_key).unwrap()[0];
        let mut settled = false;
        for frame in 1..=60u64 {
            let now = release_ns + frame * 16 * MS;
            env.now_ns = now;
            let _ = build_frame(&mut comps, &mut damage, &mut ui_motion, &mut comp_motion, &env, false);
            assert_eq!(builds.get(), builds_at_release);
            prev_layer = comp_motion.apply_and_step(now, &mut scene);
            assert_eq!(prev_layer.dirty_rects, vec![pane, pane]);
            let lx = comp_motion.live_translation(page1_key).unwrap()[0];
            let bx = comp_motion.live_translation(page2_key).unwrap()[0];
            if rtl {
                assert!(lx <= last_lx + 1e-3 && bx <= last_bx + 1e-3);
            } else {
                assert!(lx >= last_lx - 1e-3 && bx >= last_bx - 1e-3);
            }
            (last_lx, last_bx) = (lx, bx);
            if !prev_layer.any_active {
                settled = true;
                break;
            }
        }
        assert!(settled);
        assert_eq!(comp_motion.live_translation(page1_key), Some([0.0, 0.0]));
        let want_below = if rtl { -pane.width } else { pane.width };
        assert_eq!(comp_motion.live_translation(page2_key), Some([want_below, 0.0]));
    }
}

#[test]
fn offscreen_focus_registration_applies_to_popovers_only_and_uses_scroll_binding_axis() {
    use crate::paint::{MountedControl, MountedFocus, MountedHitShape, PaintCtx, ScrollSpec};
    use crate::{FocusScopeId, FocusScopeKind, GestureAxis, LocalHit, MountGeneration, MountId, StableTransformPool, WidgetId};

    let pool = StableTransformPool::<u64>::new();
    let vp = Rect::new(20.0, 40.0, 120.0, 60.0);
    let offscreen = Rect::new(260.0, 48.0, 44.0, 24.0);
    let hit = LocalHit::probe(MountId::new(WidgetId::next(), MountGeneration::INITIAL), 7);
    let spec = MountedFocus::Button.control(accesskit::NodeId(99), ctk_scene::CursorIcon::Pointer);

    let mut modal_tree: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    {
        let mut ctx = PaintCtx::from_builder(&mut modal_tree);
        ctx.with_focus_scope(FocusScopeId::modal(accesskit::NodeId(5)), FocusScopeKind::ModalDialog, |ctx| {
            ctx.with_scroll(&pool, ScrollSpec { key: 1, viewport: vp, content_height: 400.0, offset_y: 0.0, axis: GestureAxis::Horizontal }, |_, _| hit, |ctx, _| {
                let bound = MountedControl { hit, spec: MountedFocus::Button.control(accesskit::NodeId(99), ctk_scene::CursorIcon::Pointer), shape: MountedHitShape::Rect }
                    .bind(ctx, 1, offscreen, vp);
                assert!(bound.is_none());
            });
        });
    }
    let mut modal_entries = Vec::new();
    modal_tree.finish(1, None, Rect::ZERO, false, |_| 1).emit_focus_entries_with(|entry, _| modal_entries.push(entry));
    assert!(modal_entries.is_empty(), "modal dialogs must not register offscreen controls early");

    let mut pop_tree: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
    {
        let mut ctx = PaintCtx::from_builder(&mut pop_tree);
        ctx.with_focus_scope(FocusScopeId::popover(11), FocusScopeKind::Popover, |ctx| {
            ctx.with_scroll(&pool, ScrollSpec { key: 1, viewport: vp, content_height: 400.0, offset_y: 0.0, axis: GestureAxis::Horizontal }, |_, _| hit, |ctx, _| {
                let bound = MountedControl { hit, spec, shape: MountedHitShape::Rect }.bind(ctx, 1, offscreen, vp);
                assert!(bound.is_none());
            });
        });
    }
    let mut pop_entries = Vec::new();
    pop_tree.finish(1, None, Rect::ZERO, false, |_| 1).emit_focus_entries_with(|entry, _| pop_entries.push(entry));
    assert_eq!(pop_entries.len(), 1, "scrollable popover registers offscreen control for focus reveal");
    let (_, start, size) = pop_entries[0].scroll_reveal.expect("horizontal scroll_reveal");
    assert_eq!((start, size), (240, 44), "scroll_reveal must use the horizontal scroll axis");
}

#[test]
fn offscreen_focused_text_control_registers_for_reveal_without_a_hit() {
    use crate::paint::{MountedControl, MountedFocus, MountedHitShape, PaintCtx, ScrollSpec};
    use crate::{FocusScopeId, FocusScopeKind, GestureAxis, InteractionSnapshot, LocalHit, MountGeneration, MountId, StableTransformPool, WidgetId};

    let pool = StableTransformPool::<u64>::new();
    let vp = Rect::new(20.0, 40.0, 120.0, 60.0);
    let offscreen = Rect::new(20.0, 260.0, 100.0, 28.0);
    let hit = LocalHit::probe(MountId::new(WidgetId::next(), MountGeneration::INITIAL), 7);
    let node = accesskit::NodeId(99);

    for (focus, focused, expect_entry) in [
        (MountedFocus::Text, Some(node), true),
        (MountedFocus::NumericText, Some(node), true),
        (MountedFocus::Text, Some(accesskit::NodeId(100)), false),
        (MountedFocus::Button, Some(node), false),
    ] {
        let snap = InteractionSnapshot { focused_node: focused, ..InteractionSnapshot::empty() };
        let mut tree: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new([400.0, 300.0], 1.0, false, snap, ctk_scene::CornerCurve::SQUIRCLE);
        {
            let mut ctx = PaintCtx::from_builder(&mut tree);
            ctx.with_focus_scope(FocusScopeId::modal(accesskit::NodeId(5)), FocusScopeKind::ModalDialog, |ctx| {
                ctx.with_scroll(&pool, ScrollSpec { key: 1, viewport: vp, content_height: 400.0, offset_y: 0.0, axis: GestureAxis::Vertical }, |_, _| hit, |ctx, _| {
                    let bound = MountedControl { hit, spec: focus.control(node, ctk_scene::CursorIcon::Text), shape: MountedHitShape::Rect }
                        .bind(ctx, 1, offscreen, vp);
                    assert!(bound.is_none(), "offscreen control must not produce a hit");
                });
            });
        }
        let mut entries = Vec::new();
        tree.finish(1, None, Rect::ZERO, false, |_| 1).emit_focus_entries_with(|entry, _| entries.push(entry));
        assert_eq!(entries.len(), usize::from(expect_entry));
        if expect_entry {
            assert_eq!(entries[0].scroll_reveal.map(|(_, s, sz)| (s, sz)), Some((220, 28)));
        }
    }
}

#[test]
fn hold_drag_and_hold_targets_dispatch_long_press_when_move_or_up_beats_timer_tick() {
    use crate::{
        Component, ComponentInput, Components, GestureOffers, Pickup, ReorderDrag, ReorderStep,
        WindowShell, dispatch_pointer_event, dispatch_timers,
    };

    const TILE: u8 = 1;
    const TITLE: u8 = 2;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Event {
        LongPress(u8),
        Tap(u8),
        DragMoved,
        DragDropped,
    }

    #[derive(Default)]
    struct GalleryMock {
        drag: Option<ReorderDrag<u8>>,
        events: Vec<Event>,
    }

    impl Component for GalleryMock {
        type Key = u8;
        type Target = u8;
        type Msg = Event;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match *target {
                TILE => Pickup::Hold.offers().into(),
                TITLE => (GestureOffers::TAP | GestureOffers::HOLD).into(),
                _ => crate::LeafOffers::NONE,
            }
        }
        fn handle(
            &mut self,
            _: &mut (),
            hit: Option<&RoutedHit<u8, u8>>,
            rect: Rect,
            input: ComponentInput<'_, u8, u8>,
        ) -> Update<Event> {
            match input {
                ComponentInput::LongPress(_) => {
                    let target = hit.map_or(0, |h| h.target);
                    self.events.push(Event::LongPress(target));
                    Update::intent(Event::LongPress(target)).with_consumed(true)
                }
                ComponentInput::Pointer(event, _) => {
                    if Pickup::Hold.lifts(event) {
                        self.drag = Some(ReorderDrag::pickup(hit.map_or(0, |h| h.target), event, rect));
                        return Update::consumed().with_capture();
                    }
                    if let Some(drag) = self.drag.as_mut() {
                        let upd = drag.track(event, || 1);
                        let mut out = Update::consumed();
                        if upd.releases_capture() {
                            out = out.with_release();
                            self.drag = None;
                        }
                        for step in upd.intents_iter() {
                            match step {
                                ReorderStep::Moved(_) => {
                                    self.events.push(Event::DragMoved);
                                    out.push_intent(Event::DragMoved);
                                }
                                ReorderStep::Dropped(_) => {
                                    self.events.push(Event::DragDropped);
                                    out.push_intent(Event::DragDropped);
                                }
                                ReorderStep::Cancelled => {}
                            }
                        }
                        return out;
                    }
                    let target = hit.map_or(0, |h| h.target);
                    crate::button_pointer_update(event, || {
                        self.events.push(Event::Tap(target));
                        Update::intent(Event::Tap(target))
                    })
                }
                _ => Update::ignored(),
            }
        }
    }

    let vp = [390.0, 844.0];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(20.0, 20.0, 140.0, 140.0), true, None, 1, TILE);
    hits.push(Rect::new(20.0, 170.0, 140.0, 32.0), true, None, 1, TITLE);
    let tip = crate::style::TooltipCatalog::tooltip_style(
        &crate::DefaultTheme::dark(),
        crate::DefaultClass,
        crate::SurfaceTone::Opaque,
    );
    let t0 = 1_000_000_000u64;
    let ms = 1_000_000u64;

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(GalleryMock::default());
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let send = |comps: &mut Components<GalleryMock>, shell: &mut WindowShell<(), (), u8, u8>, phase, pos, at| {
        let ev = PointerEvent::touch(1, phase, pos, vp, at).with_device_ns(at);
        dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ())
    };

    let _ = send(&mut comps, &mut shell, PointerPhase::Down, [90.0, 90.0], t0);
    let mv_out = send(&mut comps, &mut shell, PointerPhase::Move, [90.2, 90.1], t0 + crate::LONG_PRESS_NS + 5 * ms);
    assert_eq!(mv_out.intents_vec(), vec![Event::LongPress(TILE)]);
    assert_eq!(shell.next_timer_ns(&comps), None);
    let tick_out = dispatch_timers(&mut comps, &mut shell, t0 + crate::LONG_PRESS_NS + 20 * ms, &tip, |_| ());
    assert!(tick_out.gestures.is_empty() && tick_out.general.intents_vec().is_empty());
    let drag_out = send(&mut comps, &mut shell, PointerPhase::Move, [180.0, 90.0], t0 + crate::LONG_PRESS_NS + 60 * ms);
    assert_eq!(drag_out.intents_vec(), vec![Event::DragMoved]);
    let drop_out = send(&mut comps, &mut shell, PointerPhase::Up, [180.0, 90.0], t0 + crate::LONG_PRESS_NS + 90 * ms);
    assert_eq!(drop_out.intents_vec(), vec![Event::DragDropped]);
    assert_eq!(
        comps.iter().next().unwrap().events,
        vec![Event::LongPress(TILE), Event::DragMoved, Event::DragDropped]
    );

    for (target, pos) in [(TILE, [90.0, 90.0]), (TITLE, [90.0, 185.0])] {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(GalleryMock::default());
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = send(&mut comps, &mut shell, PointerPhase::Down, pos, t0);
        let up_out = send(&mut comps, &mut shell, PointerPhase::Up, pos, t0 + crate::LONG_PRESS_NS + 5 * ms);
        assert_eq!(up_out.intents_vec(), vec![Event::LongPress(target)]);
        assert_eq!(comps.iter().next().unwrap().events, vec![Event::LongPress(target)]);
    }
}

#[test]
fn control_double_tap_policy_windows_timings_devices_and_widgets() {
    use crate::{
        BuildInputs, Component, ComponentInput, Components, DEFAULT_DOUBLE_CLICK_NS, DialOutcome,
        DialState, DoubleClickPolicy, GestureOffers, LeafOffers, LinearNumberPolicy, MouseButton,
        NumericBarGesture, NumericControlAction, NumericControlsState, NumericFieldBegin,
        OwnedHits, PaintCtx, PointerEvent, PointerPhase, PointerSource, RoutedHit,
        TapBinding, TextField, Update, WindowChromeState, WindowShell,
        dispatch_pointer_event,
    };

    let ms = 1_000_000u64;
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let secondary = PointerSource::Mouse { button: MouseButton::Secondary };
    let pen = PointerSource::Pen { tool_id: 7 };
    let finger1 = PointerSource::Touch { id: 1 };
    let finger2 = PointerSource::Touch { id: 2 };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ClickAct { Click(u8, u8) }

    #[derive(Default)]
    struct TapMock;
    impl Component for TapMock {
        type Key = u8;
        type Target = u8;
        type Msg = ClickAct;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_ctx: &(), target: &u8, _event: &PointerEvent, _rect: Rect) -> LeafOffers {
            match *target {
                3 => LeafOffers::gestures(GestureOffers::TAP | GestureOffers::HOLD).with_tap(TapBinding::CONTROL),
                _ => LeafOffers::tap(TapBinding::CONTROL),
            }
        }
        fn build(&mut self, _ctx: &mut BuildInputs<'_, '_, Self>, _out: &mut PaintCtx<'_, Self::Target, Self::Key>) {}
        fn handle(&mut self, _ctx: &mut (), hit: Option<&RoutedHit<u8, u8>>, _rect: Rect, input: ComponentInput<'_, u8, u8>) -> Update<ClickAct> {
            match input {
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down => {
                        let mut out = Update::consumed().with_capture();
                        if ev.activation().is_some() && let Some(h) = hit {
                            out.push_intent(ClickAct::Click(h.target, ev.click_count()));
                        }
                        out
                    }
                    PointerPhase::Move => Update::consumed(),
                    PointerPhase::Up => {
                        let mut out = Update::consumed().with_release();
                        if ev.activation().is_some() && let Some(h) = hit {
                            out.push_intent(ClickAct::Click(h.target, ev.click_count()));
                        }
                        out
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                },
                ComponentInput::LongPress(_) | ComponentInput::ContactGesture(_) => Update::consumed(),
                _ => Update::ignored(),
            }
        }
    }

    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 300.0, 200.0), true, None, 1, 1);
    hits.push(Rect::new(320.0, 0.0, 200.0, 200.0), true, None, 1, 2);
    hits.push(Rect::new(0.0, 220.0, 200.0, 60.0), true, None, 1, 3);

    let run_pair = |policy: DoubleClickPolicy, vp: [f32; 2], s1: PointerSource, p1: [f32; 2], d1: u64, u1: u64, s2: PointerSource, p2: [f32; 2], d2: u64, u2: u64, ui_now: Option<u64>| -> Vec<ClickAct> {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TapMock);
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        assert!(!shell.set_window_chrome(&mut comps, WindowChromeState { double_click: policy, ..Default::default() }));
        let mut send = |src, phase, pos, dev_ns| {
            let now = ui_now.unwrap_or(dev_ns);
            let ev = PointerEvent::from_source(src, phase, pos, vp, now).with_device_ns(dev_ns);
            dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
        };
        let mut acts = Vec::new();
        acts.extend(send(s1, PointerPhase::Down, p1, d1));
        acts.extend(send(s1, PointerPhase::Up, p1, u1));
        acts.extend(send(s2, PointerPhase::Down, p2, d2));
        acts.extend(send(s2, PointerPhase::Up, p2, u2));
        acts
    };

    let dist_cases: &[([f32; 2], [f32; 2], bool, &str)] = &[
        ([400.0, 800.0], [99.9, 0.0], true, "small 99.9"),
        ([400.0, 800.0], [100.0, 0.0], false, "small 100.0 strict"),
        ([400.0, 800.0], [59.9, 80.0], true, "small diag < 100"),
        ([400.0, 800.0], [60.0, 80.0], false, "small diag == 100"),
        ([400.0, 800.0], [90.0, 0.0], true, "small 90"),
        ([400.0, 800.0], [120.0, 0.0], false, "small 120"),
        ([719.0, 960.0], [99.9, 0.0], true, "719x960 99.9"),
        ([719.0, 960.0], [100.0, 0.0], false, "719x960 100"),
        ([720.0, 959.0], [120.0, 0.0], false, "720x959 120"),
        ([720.0, 960.0], [120.0, 0.0], true, "720x960 120"),
        ([720.0, 960.0], [149.9, 0.0], true, "720x960 149.9"),
        ([720.0, 960.0], [150.0, 0.0], false, "720x960 150 strict"),
        ([720.0, 960.0], [89.9, 120.0], true, "large diag < 150"),
        ([720.0, 960.0], [90.0, 120.0], false, "large diag == 150"),
        ([960.0, 720.0], [120.0, 0.0], true, "rotated 960x720 120"),
        ([1024.0, 1366.0], [120.0, 0.0], true, "1024x1366 120"),
    ];
    for &(vp, delta, expect_double, label) in dist_cases {
        for src in [mouse, pen, finger1] {
            let p1 = [20.0, 20.0];
            let p2 = [p1[0] + delta[0], p1[1] + delta[1]];
            let acts = run_pair(DoubleClickPolicy::default(), vp, src, p1, 10 * ms, 20 * ms, src, p2, 100 * ms, 120 * ms, None);
            let want = vec![ClickAct::Click(1, 1), ClickAct::Click(1, if expect_double { 2 } else { 1 })];
            assert_eq!(acts, want, "{label} {src:?}");
        }
    }

    struct TimeCase {
        policy: DoubleClickPolicy,
        src: PointerSource,
        d1: u64,
        u1: u64,
        d2: u64,
        u2: u64,
        expect_double: bool,
        label: &'static str,
    }
    let appkit = DoubleClickPolicy { interval_ns: 600 * ms, distance: 5.0 };
    let win32 = DoubleClickPolicy { interval_ns: 500 * ms, distance: 2.0 };
    let time_cases = [
        TimeCase { policy: DoubleClickPolicy::default(), src: finger1, d1: 100 * ms, u1: 250 * ms, d2: 289 * ms, u2: 310 * ms, expect_double: false, label: "finger 39ms min" },
        TimeCase { policy: DoubleClickPolicy::default(), src: finger1, d1: 100 * ms, u1: 250 * ms, d2: 290 * ms, u2: 310 * ms, expect_double: true, label: "finger 40ms min" },
        TimeCase { policy: DoubleClickPolicy::default(), src: finger1, d1: 100 * ms, u1: 250 * ms, d2: 550 * ms, u2: 1_500 * ms, expect_double: true, label: "finger 300ms Down2 with late Up2" },
        TimeCase { policy: DoubleClickPolicy::default(), src: finger1, d1: 100 * ms, u1: 250 * ms, d2: 551 * ms, u2: 580 * ms, expect_double: false, label: "finger 301ms" },
        TimeCase { policy: DoubleClickPolicy::default(), src: pen, d1: 100 * ms, u1: 280 * ms, d2: 319 * ms, u2: 340 * ms, expect_double: false, label: "pen 39ms min" },
        TimeCase { policy: DoubleClickPolicy::default(), src: pen, d1: 100 * ms, u1: 280 * ms, d2: 320 * ms, u2: 340 * ms, expect_double: true, label: "pen 40ms min" },
        TimeCase { policy: DoubleClickPolicy::default(), src: pen, d1: 100 * ms, u1: 280 * ms, d2: 580 * ms, u2: 900 * ms, expect_double: true, label: "pen 300ms Down2" },
        TimeCase { policy: DoubleClickPolicy::default(), src: pen, d1: 100 * ms, u1: 280 * ms, d2: 581 * ms, u2: 610 * ms, expect_double: false, label: "pen 301ms" },
        TimeCase { policy: DoubleClickPolicy::default(), src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 500 * ms, u2: 550 * ms, expect_double: true, label: "mouse default 350ms" },
        TimeCase { policy: DoubleClickPolicy::default(), src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 500 * ms, u2: 551 * ms, expect_double: false, label: "mouse default 351ms" },
        TimeCase { policy: appkit, src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 700 * ms, u2: 750 * ms, expect_double: true, label: "appkit mouse 550ms" },
        TimeCase { policy: appkit, src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 700 * ms, u2: 801 * ms, expect_double: false, label: "appkit mouse 601ms" },
        TimeCase { policy: win32, src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 650 * ms, u2: 680 * ms, expect_double: true, label: "win32 mouse 480ms ignores 2px dist" },
        TimeCase { policy: win32, src: mouse, d1: 100 * ms, u1: 200 * ms, d2: 650 * ms, u2: 701 * ms, expect_double: false, label: "win32 mouse 501ms" },
        TimeCase { policy: DoubleClickPolicy::default(), src: finger1, d1: 500 * ms, u1: 520 * ms, d2: 400 * ms, u2: 420 * ms, expect_double: false, label: "backwards time" },
    ];
    for tc in time_cases {
        let acts = run_pair(tc.policy, [400.0, 800.0], tc.src, [20.0, 20.0], tc.d1, tc.u1, tc.src, [110.0, 20.0], tc.d2, tc.u2, None);
        let want = vec![ClickAct::Click(1, 1), ClickAct::Click(1, if tc.expect_double { 2 } else { 1 })];
        assert_eq!(acts, want, "{}", tc.label);
    }

    let batched_ok = run_pair(DoubleClickPolicy::default(), [400.0, 800.0], finger1, [20.0, 20.0], 100 * ms, 120 * ms, finger1, [110.0, 20.0], 400 * ms, 470 * ms, Some(9_000 * ms));
    assert_eq!(batched_ok, vec![ClickAct::Click(1, 1), ClickAct::Click(1, 2)]);
    let batched_late = run_pair(DoubleClickPolicy::default(), [400.0, 800.0], finger1, [20.0, 20.0], 100 * ms, 120 * ms, finger1, [110.0, 20.0], 421 * ms, 470 * ms, Some(9_000 * ms));
    assert_eq!(batched_late, vec![ClickAct::Click(1, 1), ClickAct::Click(1, 1)]);

    assert_eq!(
        run_pair(DoubleClickPolicy::default(), [400.0, 800.0], finger1, [20.0, 20.0], 10 * ms, 20 * ms, finger2, [110.0, 20.0], 100 * ms, 120 * ms, None),
        vec![ClickAct::Click(1, 1), ClickAct::Click(1, 2)],
    );
    for (s1, s2) in [(finger1, pen), (mouse, finger1), (pen, mouse)] {
        assert_eq!(
            run_pair(DoubleClickPolicy::default(), [400.0, 800.0], s1, [20.0, 20.0], 10 * ms, 20 * ms, s2, [30.0, 20.0], 100 * ms, 120 * ms, None),
            vec![ClickAct::Click(1, 1), ClickAct::Click(1, 1)],
        );
    }
    assert_eq!(
        run_pair(DoubleClickPolicy::default(), [400.0, 800.0], mouse, [20.0, 20.0], 10 * ms, 20 * ms, mouse, [350.0, 20.0], 100 * ms, 120 * ms, None),
        vec![ClickAct::Click(1, 1), ClickAct::Click(2, 1)],
    );

    {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TapMock);
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let vp = [400.0, 800.0];
        let send = |comps: &mut Components<TapMock>, shell: &mut WindowShell<(), (), u8, u8>, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
            dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
        };
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Down, [20.0, 20.0], 10 * ms), vec![]);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [20.0, 20.0], 20 * ms), vec![ClickAct::Click(1, 1)]);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [20.0, 20.0], 50 * ms);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Move, [312.0, 20.0], 60 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 70 * ms), vec![]);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 100 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 110 * ms), vec![ClickAct::Click(1, 1)]);
        let _ = send(&mut comps, &mut shell, secondary, PointerPhase::Down, [60.0, 20.0], 130 * ms);
        let _ = send(&mut comps, &mut shell, secondary, PointerPhase::Up, [60.0, 20.0], 140 * ms);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 160 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 170 * ms), vec![ClickAct::Click(1, 1)]);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 200 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 210 * ms), vec![ClickAct::Click(1, 2)]);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 240 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 250 * ms), vec![ClickAct::Click(1, 1)]);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 280 * ms);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Cancel, [60.0, 20.0], 290 * ms);
        let _ = send(&mut comps, &mut shell, mouse, PointerPhase::Down, [60.0, 20.0], 310 * ms);
        assert_eq!(send(&mut comps, &mut shell, mouse, PointerPhase::Up, [60.0, 20.0], 320 * ms), vec![ClickAct::Click(1, 1)]);

        let _ = send(&mut comps, &mut shell, finger1, PointerPhase::Down, [40.0, 240.0], 1_000 * ms);
        assert_eq!(send(&mut comps, &mut shell, finger1, PointerPhase::Up, [40.0, 240.0], 1_020 * ms), vec![ClickAct::Click(3, 1)]);
        let _ = send(&mut comps, &mut shell, finger1, PointerPhase::Down, [40.0, 240.0], 1_500 * ms);
        let due = shell.next_timer_ns(&comps).unwrap();
        let tip = crate::style::TooltipCatalog::tooltip_style(&crate::DefaultTheme::dark(), crate::DefaultClass, crate::SurfaceTone::Opaque);
        let _ = crate::dispatch_timers(&mut comps, &mut shell, due, &tip, |_| ());
        assert_eq!(send(&mut comps, &mut shell, finger1, PointerPhase::Up, [40.0, 240.0], due + 10 * ms), vec![]);
        let _ = send(&mut comps, &mut shell, finger1, PointerPhase::Down, [40.0, 240.0], due + 80 * ms);
        assert_eq!(send(&mut comps, &mut shell, finger1, PointerPhase::Up, [40.0, 240.0], due + 100 * ms), vec![ClickAct::Click(3, 1)]);
    }

    {
        struct DialRig { dial: DialState, rect: Rect }
        impl Component for DialRig {
            type Key = u8;
            type Target = u8;
            type Msg = DialOutcome;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::CONTROL) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<DialOutcome> {
                let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let out = self.dial.handle_pointer(ev, self.rect, 45.0, Some(0.0));
                let upd = Update::intent(out);
                match ev.phase {
                    PointerPhase::Down if !ev.is_double_click() => upd.with_capture(),
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => upd.with_release(),
                    _ => upd,
                }
            }
        }
        let rect = Rect::new(0.0, 0.0, 140.0, 140.0);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DialRig { dial: DialState::new(), rect });
        let mut dhits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        dhits.push(rect, true, None, 1, 1);
        let vp = [400.0, 800.0];
        let p1 = [25.0, 70.0];
        let p2 = [115.0, 70.0];
        let send = |comps: &mut Components<DialRig>, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
            let hit = dhits.routed_hit_scrolled(pos, &[]);
            comps.route_mounted_pointer(&mut (), &dhits, &[], ev, hit).0.intents_vec()
        };
        let _ = send(&mut comps, finger1, PointerPhase::Down, p1, 10 * ms);
        let _ = send(&mut comps, finger1, PointerPhase::Up, p1, 30 * ms);
        let d2 = send(&mut comps, finger2, PointerPhase::Down, p2, 230 * ms);
        assert_eq!(d2, vec![DialOutcome::DoubleTapReset { default_deg: Some(0.0), fallback_deg: 0.0 }]);
        assert!(!comps.has_capture());
        assert_eq!(send(&mut comps, finger2, PointerPhase::Move, [115.0, 110.0], 250 * ms), vec![]);
        assert_eq!(send(&mut comps, finger2, PointerPhase::Up, [115.0, 110.0], 280 * ms), vec![]);

        let _ = send(&mut comps, finger1, PointerPhase::Down, p1, 2_000 * ms);
        let _ = send(&mut comps, finger1, PointerPhase::Up, p1, 2_020 * ms);
        let _ = send(&mut comps, finger1, PointerPhase::Down, p2, 2_500 * ms);
        let _ = send(&mut comps, finger1, PointerPhase::Move, [115.0, 110.0], 2_520 * ms);
        let u_drag = send(&mut comps, finger1, PointerPhase::Up, [115.0, 110.0], 2_540 * ms);
        assert!(matches!(u_drag.as_slice(), [DialOutcome::Changed { commit: true, .. }]));
    }

    {
        struct NumRig { ctrls: NumericControlsState<&'static str, LinearNumberPolicy>, policy: LinearNumberPolicy, rect: Rect }
        impl Component for NumRig {
            type Key = u8;
            type Target = u8;
            type Msg = NumericControlAction<&'static str>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::CONTROL) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<NumericControlAction<&'static str>> {
                let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let target = hit.map(|h| h.target);
                self.ctrls.pointer(ev, 1.0, || match target {
                    Some(1) => Some(crate::widget::number_field::NumericTarget::Label("size", self.rect, self.policy)),
                    Some(2) => Some(crate::widget::number_field::NumericTarget::Readout(NumericFieldBegin {
                        id: "size", rect: self.rect, value: 80.0, font_size: 13.0, scale: 1.0, policy: self.policy,
                        bar: Some(NumericBarGesture { track: self.rect, on_number: true }),
                    })),
                    Some(3) => Some(crate::widget::number_field::NumericTarget::Readout(NumericFieldBegin {
                        id: "size", rect: self.rect, value: 80.0, font_size: 13.0, scale: 1.0, policy: self.policy,
                        bar: Some(NumericBarGesture { track: self.rect, on_number: false }),
                    })),
                    _ => None,
                }).unwrap_or_else(Update::ignored)
            }
        }
        let policy = LinearNumberPolicy::new(0.0, 100.0, 1.0, 0).with_default(50.0);
        let rect = Rect::new(0.0, 0.0, 200.0, 28.0);
        let vp = [400.0, 800.0];
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_double_click_policy(appkit);
        comps.push(NumRig { ctrls: NumericControlsState::new(), policy, rect });
        let send_t = |comps: &mut Components<NumRig>, target: u8, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
            comps.route_pointer_with_hit(&mut (), ev, Some((RoutedHit { owner: 1, target }, rect))).intents_vec()
        };
        let _ = send_t(&mut comps, 1, mouse, PointerPhase::Down, [10.0, 14.0], 10 * ms);
        let _ = send_t(&mut comps, 1, mouse, PointerPhase::Up, [10.0, 14.0], 20 * ms);
        let d2 = send_t(&mut comps, 1, mouse, PointerPhase::Down, [100.0, 14.0], 520 * ms);
        assert!(d2.is_empty());
        let u2 = send_t(&mut comps, 1, mouse, PointerPhase::Up, [100.0, 14.0], 550 * ms);
        assert_eq!(u2, vec![NumericControlAction::DoubleTapReset { id: "size", default: Some(50.0), fallback: None, press: None }]);

        let _ = send_t(&mut comps, 2, finger1, PointerPhase::Down, [150.0, 14.0], 2_000 * ms);
        let _ = send_t(&mut comps, 2, finger1, PointerPhase::Up, [150.0, 14.0], 2_020 * ms);
        let _ = send_t(&mut comps, 3, finger1, PointerPhase::Down, [40.0, 14.0], 2_100 * ms);
        let u_other = send_t(&mut comps, 3, finger1, PointerPhase::Up, [40.0, 14.0], 2_120 * ms);
        assert!(!u_other.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { .. })));
        let d_reset = send_t(&mut comps, 3, finger1, PointerPhase::Down, [130.0, 14.0], 2_300 * ms);
        assert!(matches!(
            d_reset.as_slice(),
            [NumericControlAction::DoubleTapReset { id: "size", default: None, fallback: Some(_), press: None }]
        ));
        let u_reset = send_t(&mut comps, 3, finger1, PointerPhase::Up, [130.0, 14.0], 2_350 * ms);
        assert!(u_reset.is_empty());
    }

    {
        struct TextRig(TextField);
        impl Component for TextRig {
            type Key = u8;
            type Target = u8;
            type Msg = crate::TextFieldEvent;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
                match input {
                    ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                    ComponentInput::Key(key, _) => self.0.key(key),
                    _ => Update::ignored(),
                }
            }
        }
        let rect = Rect::new(0.0, 0.0, 400.0, 24.0);
        let mut field = TextField::default();
        field.place(Some(rect));
        field.open("alpha beta gamma delta", 13.0, 1.0);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_double_click_policy(appkit);
        comps.push(TextRig(field));
        let mut thits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        thits.push(rect, true, None, 1, 1);
        let vp = [1024.0, 1366.0];
        let send = |comps: &mut Components<TextRig>, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
            let hit = thits.routed_hit_scrolled(pos, &[]);
            let _ = comps.route_mounted_pointer(&mut (), &thits, &[], ev, hit);
        };
        let copy_sel = |comps: &mut Components<TextRig>| {
            let k = text_key(0x63, "", true, false);
            comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec()
        };
        send(&mut comps, mouse, PointerPhase::Down, [10.0, 12.0], 10 * ms);
        send(&mut comps, mouse, PointerPhase::Up, [10.0, 12.0], 20 * ms);
        send(&mut comps, mouse, PointerPhase::Down, [90.0, 12.0], 100 * ms);
        send(&mut comps, mouse, PointerPhase::Up, [90.0, 12.0], 110 * ms);
        assert!(copy_sel(&mut comps).is_empty());

        send(&mut comps, mouse, PointerPhase::Down, [12.0, 12.0], 1_000 * ms);
        send(&mut comps, mouse, PointerPhase::Up, [12.0, 12.0], 1_010 * ms);
        send(&mut comps, mouse, PointerPhase::Down, [16.0, 12.0], 1_500 * ms);
        send(&mut comps, mouse, PointerPhase::Up, [16.0, 12.0], 1_510 * ms);
        assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("alpha".into())]);
        send(&mut comps, mouse, PointerPhase::Down, [16.0, 12.0], 1_900 * ms);
        send(&mut comps, mouse, PointerPhase::Up, [16.0, 12.0], 1_910 * ms);
        assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("alpha beta gamma delta".into())]);

        send(&mut comps, finger1, PointerPhase::Down, [12.0, 12.0], 3_000 * ms);
        send(&mut comps, finger1, PointerPhase::Up, [12.0, 12.0], 3_020 * ms);
        send(&mut comps, finger2, PointerPhase::Down, [16.0, 12.0], 3_120 * ms);
        assert!(comps.has_capture(), "touch text Down2 retains capture for drag selection");
        assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("alpha".into())]);
        send(&mut comps, finger2, PointerPhase::Up, [16.0, 12.0], 3_140 * ms);
        send(&mut comps, finger1, PointerPhase::Down, [16.0, 12.0], 3_240 * ms);
        assert_eq!(copy_sel(&mut comps), [Effect::WriteClipboardText("alpha beta gamma delta".into())]);
        send(&mut comps, finger1, PointerPhase::Up, [16.0, 12.0], 3_260 * ms);

        let touch_spec = TapBinding::CONTROL.within(16.0, 8.0).resolve_spec(finger1, vp, contact_gestures::Policy::logical(1.0), DoubleClickPolicy::default());
        assert_eq!((touch_spec.clock, touch_spec.min_gap_ns, touch_spec.max_gap_ns, touch_spec.distance), (contact_gestures::TapClock::UpToDown, crate::MIN_DOUBLE_TAP_NS, crate::DEFAULT_DOUBLE_TAP_NS, 16.0));
        let mouse_spec = TapBinding::CONTROL.within(16.0, 8.0).resolve_spec(mouse, vp, contact_gestures::Policy::logical(1.0), DoubleClickPolicy::default());
        assert_eq!((mouse_spec.clock, mouse_spec.min_gap_ns, mouse_spec.max_gap_ns, mouse_spec.distance), (contact_gestures::TapClock::UpToUp, 0, DEFAULT_DOUBLE_CLICK_NS, 8.0));
    }
}

#[test]
fn slider_precision_uses_resolved_hold_and_device_time() {
    use crate::component::SliderPrecision;
    let ms = 1_000_000u64;
    let track = Rect::new(0.0, 0.0, 100.0, 20.0);
    let policy = contact_gestures::Policy { hold_ms: 250, double_tap_ms: 300, slop: 8.0 };
    let down = PointerEvent::touch(1, PointerPhase::Down, [50.0, 10.0], [200.0, 100.0], 1_000 * ms)
        .with_device_ns(100 * ms)
        .with_policy(policy);
    let mut precision = SliderPrecision::new(&down, 0.5);
    let before = PointerEvent::touch(1, PointerPhase::Move, [52.0, 10.0], [200.0, 100.0], 2_000 * ms)
        .with_device_ns(349 * ms)
        .with_policy(contact_gestures::Policy::logical(1.0));
    let mapped_before = precision.mapped_pos(&before, track, false);
    assert!((mapped_before[0] - 52.0).abs() < 1e-4, "must use device_ns (< 250ms), not now_ns");
    let at = PointerEvent::touch(1, PointerPhase::Move, [60.0, 10.0], [200.0, 100.0], 2_001 * ms)
        .with_device_ns(350 * ms)
        .with_policy(contact_gestures::Policy::logical(1.0));
    let mapped_at = precision.mapped_pos(&at, track, false);
    assert!((mapped_at[0] - 54.0).abs() < 1e-4, "latched 250ms device hold activates 0.25x gain");
}

#[test]
fn touch_double_tap_fires_on_second_down_before_release() {
    use crate::{
        BuildInputs, Component, ComponentInput, Components, GestureOffers, LeafOffers, PaintCtx, PointerEvent,
        PointerPhase, PointerSource, RoutedHit, TapBinding, Update, WindowShell, dispatch_pointer_event,
    };

    #[derive(Default)]
    struct DoubleTapProbe;
    impl Component for DoubleTapProbe {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, PointerPhase, u8);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                1 => LeafOffers::tap(TapBinding::CONTROL),
                2 => LeafOffers::gestures(GestureOffers::TAP | GestureOffers::HOLD).with_tap(TapBinding::CONTROL),
                3 => LeafOffers::gestures(GestureOffers::TAP_YIELDING_DRAGS),
                4 => LeafOffers::gestures(GestureOffers::scroll(contact_gestures::Axis::Vertical)),
                _ => LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0.0, 0.0, 200.0, 100.0), None, 1);
            out.hit_raw(Rect::new(0.0, 120.0, 200.0, 100.0), None, 2);
            out.hit_raw(Rect::new(0.0, 240.0, 200.0, 100.0), None, 4);
            let child = out.begin_hit_children(&4);
            out.hit_raw(Rect::new(0.0, 240.0, 200.0, 100.0), None, 3);
            out.end_hit_children(child);
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<(u8, PointerPhase, u8)> {
            match input {
                ComponentInput::Pointer(ev, _) => {
                    let mut out = match ev.phase {
                        PointerPhase::Down => Update::consumed().with_capture(),
                        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                        PointerPhase::Move => Update::consumed(),
                    };
                    if ev.activation().is_some() && let Some(h) = hit {
                        out.push_intent((h.target, ev.phase, ev.click_count()));
                    }
                    out
                }
                _ => Update::ignored(),
            }
        }
    }

    let ms = 1_000_000u64;
    let vp = [400.0, 800.0];
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(DoubleTapProbe);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let send = |comps: &mut Components<DoubleTapProbe>, shell: &mut WindowShell<(), (), u8, u8>, src, phase, pos, t| {
        let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
    };
    let f1 = PointerSource::Touch { id: 1 };
    let f2 = PointerSource::Touch { id: 2 };
    let pen = PointerSource::Pen { tool_id: 5 };

    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Down, [40.0, 40.0], 10 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Up, [40.0, 40.0], 30 * ms), vec![(1, PointerPhase::Up, 1)]);
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Down, [60.0, 40.0], 130 * ms), vec![(1, PointerPhase::Down, 2)]);
    assert!(!comps.has_capture(), "discrete Down2 strips capture");
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Move, [80.0, 40.0], 150 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Up, [80.0, 40.0], 180 * ms), vec![]);

    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Down, [40.0, 160.0], 1_000 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Move, [49.0, 160.0], 1_010 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Up, [49.0, 160.0], 1_020 * ms), vec![(2, PointerPhase::Up, 1)], "9pt drift still clicks under A");
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Down, [49.0, 160.0], 1_120 * ms), vec![], "9pt drift on Tap 1 must not seed Down2");
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Up, [49.0, 160.0], 1_140 * ms), vec![(2, PointerPhase::Up, 1)]);
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Down, [52.0, 160.0], 1_240 * ms), vec![(2, PointerPhase::Down, 2)], "deferred Tap 2 fires on Down2");
    assert_eq!(shell.next_timer_ns(&comps), None, "discrete Down2 skips hold timer");
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Up, [52.0, 160.0], 1_900 * ms), vec![]);

    assert_eq!(send(&mut comps, &mut shell, pen, PointerPhase::Down, [40.0, 40.0], 3_000 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, pen, PointerPhase::Up, [40.0, 40.0], 3_020 * ms), vec![(1, PointerPhase::Up, 1)]);
    assert_eq!(send(&mut comps, &mut shell, pen, PointerPhase::Down, [55.0, 40.0], 3_120 * ms), vec![(1, PointerPhase::Down, 2)]);
    assert_eq!(send(&mut comps, &mut shell, pen, PointerPhase::Cancel, [55.0, 40.0], 3_140 * ms), vec![]);

    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Down, [40.0, 280.0], 4_000 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f1, PointerPhase::Up, [40.0, 280.0], 4_020 * ms), vec![(3, PointerPhase::Up, 1)]);
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Down, [40.0, 280.0], 4_120 * ms), vec![], "unbound scrollable button follows A");
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Move, [40.0, 320.0], 4_140 * ms), vec![]);
    assert_eq!(send(&mut comps, &mut shell, f2, PointerPhase::Up, [40.0, 320.0], 4_160 * ms), vec![], "rapid drag on unbound button scrolls");
}

#[test]
fn mouse_text_and_title_use_down_to_down_and_ordinary_control_keeps_in_bounds_drift() {
    use crate::*;
    use crate::window_chrome::{WindowCapabilities, WindowChromeInteraction, WindowChromeState};
    let ms = 1_000_000u64;
    let vp = [400.0, 800.0];
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let os_350 = DoubleClickPolicy { interval_ns: 350 * ms, distance: 8.0 };

    {
        struct TextRig(TextField);
        impl Component for TextRig {
            type Key = u8;
            type Target = u8;
            type Msg = crate::TextFieldEvent;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
                match input {
                    ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                    ComponentInput::Key(key, _) => self.0.key(key),
                    _ => Update::ignored(),
                }
            }
        }
        let rect = Rect::new(0.0, 0.0, 200.0, 28.0);
        let mut tf = TextField::default();
        tf.place(Some(rect));
        tf.open("hello world", 14.0, 1.0);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_double_click_policy(os_350);
        comps.push(TextRig(tf));
        let send = |comps: &mut Components<TextRig>, phase, t| {
            let ev = PointerEvent::from_source(mouse, phase, [20.0, 14.0], vp, t).with_device_ns(t);
            comps.route_pointer_with_hit(&mut (), ev, Some((RoutedHit { owner: 1, target: 1 }, rect)))
        };
        let _ = send(&mut comps, PointerPhase::Down, 10 * ms);
        let _ = send(&mut comps, PointerPhase::Up, 310 * ms);
        let _ = send(&mut comps, PointerPhase::Down, 410 * ms);
        let k = text_key(0x63, "", true, false);
        let copied = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec();
        assert!(copied.is_empty(), "mouse text Down1=10/Up1=310/Down2=410 exceeds 350ms Down->Down: {copied:?}");
    }

    {
        struct DragTextRig(TextField);
        impl Component for DragTextRig {
            type Key = u8;
            type Target = u8;
            type Msg = crate::TextFieldEvent;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
                match input {
                    ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                    ComponentInput::Key(key, _) => self.0.key(key),
                    _ => Update::ignored(),
                }
            }
        }
        let rect = Rect::new(0.0, 0.0, 200.0, 28.0);
        let mut tf = TextField::default();
        tf.place(Some(rect));
        tf.open("abcdefghijklm world", 14.0, 1.0);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_gesture_policy(contact_gestures::Policy::logical(1.0));
        comps.set_double_click_policy(os_350);
        comps.push(DragTextRig(tf));
        let send = |comps: &mut Components<DragTextRig>, phase, pos, t| {
            let ev = PointerEvent::from_source(mouse, phase, pos, vp, t).with_device_ns(t);
            comps.route_pointer_with_hit(&mut (), ev, Some((RoutedHit { owner: 1, target: 1 }, rect)))
        };
        let _ = send(&mut comps, PointerPhase::Down, [16.0, 14.0], 10 * ms);
        let _ = send(&mut comps, PointerPhase::Move, [28.0, 14.0], 30 * ms);
        let _ = send(&mut comps, PointerPhase::Up, [28.0, 14.0], 50 * ms);
        let _ = send(&mut comps, PointerPhase::Down, [16.0, 14.0], 110 * ms);
        let k = text_key(0x63, "", true, false);
        let copied = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec();
        assert!(copied.is_empty(), "mouse selection drag of 12 pt must invalidate text double-click seed so next click places caret: {copied:?}");
    }

    {
        struct TitleRig(WindowChromeInteraction);
        impl Component for TitleRig {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TITLE) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
                match input {
                    ComponentInput::Pointer(ev, interaction) => self.0.handle_pointer(hit.is_some(), None, ev, interaction).unwrap_or_else(Update::ignored),
                    _ => Update::ignored(),
                }
            }
        }
        let rect = Rect::new(0.0, 0.0, 400.0, 40.0);
        let mut chrome = WindowChromeInteraction::new();
        chrome.set_chrome(WindowChromeState { capabilities: WindowCapabilities { maximize: true, ..Default::default() }, double_click: os_350, ..Default::default() });
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_double_click_policy(os_350);
        comps.push(TitleRig(chrome));
        let send = |comps: &mut Components<TitleRig>, phase, t| {
            let ev = PointerEvent::from_source(mouse, phase, [100.0, 20.0], vp, t).with_device_ns(t);
            comps.route_pointer_with_hit(&mut (), ev, Some((RoutedHit { owner: 1, target: 1 }, rect)))
        };
        let _ = send(&mut comps, PointerPhase::Down, 10 * ms);
        let _ = send(&mut comps, PointerPhase::Up, 310 * ms);
        let d2 = send(&mut comps, PointerPhase::Down, 410 * ms);
        assert!(
            !d2.ops.iter().any(|op| matches!(op, crate::UpdateOp::WindowCommand(crate::WindowCommand::ToggleMaximize))),
            "mouse title Down1=10/Up1=310/Down2=410 exceeds 350ms Down->Down"
        );
    }

    {
        struct BtnRig;
        impl Component for BtnRig {
            type Key = u8;
            type Target = u8;
            type Msg = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::CONTROL) }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
                paint.hit_raw(Rect::new(0.0, 0.0, 40.0, 40.0), None, 1);
            }
            fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<u8> {
                match input {
                    ComponentInput::Pointer(ev, _) => button_pointer_update(ev, || Update::intent(ev.click_count())),
                    _ => Update::ignored(),
                }
            }
        }
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_gesture_policy(contact_gestures::Policy::logical(1.0));
        comps.set_double_click_policy(os_350);
        comps.push(BtnRig);
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let hits = assembly.hits;
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let send = |comps: &mut Components<BtnRig>, shell: &mut WindowShell<(), (), u8, u8>, phase, pos, t| {
            let ev = PointerEvent::from_source(mouse, phase, pos, vp, t).with_device_ns(t);
            dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
        };
        assert_eq!(send(&mut comps, &mut shell, PointerPhase::Down, [10.0, 20.0], 10 * ms), vec![]);
        assert_eq!(send(&mut comps, &mut shell, PointerPhase::Move, [19.0, 20.0], 20 * ms), vec![]);
        assert_eq!(send(&mut comps, &mut shell, PointerPhase::Up, [19.0, 20.0], 30 * ms), vec![1]);
        assert_eq!(send(&mut comps, &mut shell, PointerPhase::Down, [19.0, 20.0], 130 * ms), vec![]);
        assert_eq!(send(&mut comps, &mut shell, PointerPhase::Up, [19.0, 20.0], 150 * ms), vec![2], "9 pt mouse release inside ordinary button must still double-click");
    }
}

#[test]
fn mouse_press_activated_control_does_not_emit_release_double_click() {
    use crate::*;
    struct PressBtn;
    impl Component for PressBtn {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn activate_on(_: &(), _: &u8) -> ActivateOn { ActivateOn::Press }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::CONTROL) }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 40.0, 40.0), None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<u8> {
            match input {
                ComponentInput::Pointer(ev, _) => {
                    let mut out = match ev.phase {
                        PointerPhase::Down => Update::consumed().with_capture(),
                        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                        PointerPhase::Move => Update::consumed(),
                    };
                    if ev.phase == PointerPhase::Up && ev.is_double_click() { out.push_intent(ev.click_count()); }
                    out
                }
                _ => Update::ignored(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(PressBtn);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |phase, t| {
        let ev = PointerEvent::from_source(mouse, phase, [20.0, 20.0], vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
    };
    let _ = send(PointerPhase::Down, 10 * ms);
    let _ = send(PointerPhase::Up, 20 * ms);
    let _ = send(PointerPhase::Down, 80 * ms);
    assert!(send(PointerPhase::Up, 90 * ms).is_empty(), "ActivateOn::Press control must not deliver release double-click");
}

#[test]
fn mouse_fourth_click_in_text_field_keeps_line_selection() {
    use crate::*;
    struct TextRig(TextField);
    impl Component for TextRig {
        type Key = u8;
        type Target = u8;
        type Msg = crate::TextFieldEvent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers { LeafOffers::tap(TapBinding::TEXT) }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<crate::TextFieldEvent> {
            match input {
                ComponentInput::Pointer(ev, _) => self.0.pointer(ev, hit.is_some()),
                ComponentInput::Key(key, _) => self.0.key(key),
                _ => Update::ignored(),
            }
        }
    }
    let vp = [400.0, 200.0];
    let ms = 1_000_000u64;
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let rect = Rect::new(0.0, 0.0, 200.0, 28.0);
    let mut tf = TextField::default();
    tf.place(Some(rect));
    tf.open("hello world", 14.0, 1.0);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(TextRig(tf));
    for i in 0..4u64 {
        let t = (10 + i * 50) * ms;
        let d = PointerEvent::from_source(mouse, PointerPhase::Down, [20.0, 14.0], vp, t).with_device_ns(t);
        let _ = comps.route_pointer_with_hit(&mut (), d, Some((RoutedHit { owner: 1, target: 1 }, rect)));
        let u = PointerEvent::from_source(mouse, PointerPhase::Up, [20.0, 14.0], vp, t + 10 * ms).with_device_ns(t + 10 * ms);
        let _ = comps.route_pointer_with_hit(&mut (), u, Some((RoutedHit { owner: 1, target: 1 }, rect)));
    }
    let k = text_key(0x63, "", true, false);
    let copied = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None))).effects_vec();
    assert_eq!(copied, vec![Effect::WriteClipboardText("hello world".into())], "fourth mouse click must keep full line selection");
}

#[test]
fn dial_copy_and_idle_blur_clear_double_click_seed() {
    use crate::*;
    use crate::widget::dial::{DialOutcome, DialState};
    struct DialComp { dial: DialState, rect: Rect, deg: f64, node: accesskit::NodeId }
    impl Component for DialComp {
        type Key = u8;
        type Target = u8;
        type Msg = DialOutcome;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::from(GestureOffers::direct_surface()).with_tap(TapBinding::CONTROL)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(self.rect, None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<DialOutcome> {
            match input {
                ComponentInput::Pointer(ev, _) => {
                    let out = self.dial.handle_pointer(ev, self.rect, self.deg, Some(0.0));
                    if let DialOutcome::Changed { degrees, .. } = out { self.deg = degrees; }
                    let mut upd = Update::intent(out).with_focus(self.node);
                    upd = match ev.phase {
                        PointerPhase::Down => upd.with_capture(),
                        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => upd.with_release(),
                        PointerPhase::Move => upd,
                    };
                    upd
                }
                ComponentInput::Key(key, _) => {
                    let out = self.dial.handle_key(key, self.deg, Some(0.0));
                    if matches!(out, DialOutcome::Ignored) { Update::ignored() } else { Update::intent(out) }
                }
                ComponentInput::FocusLost(_) => {
                    let _ = self.dial.cancel();
                    Update::consumed()
                }
                _ => Update::ignored(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let rect = Rect::new(0.0, 0.0, 28.0, 28.0);
    let node = accesskit::NodeId(901);
    let other = accesskit::NodeId(902);
    for case in ["copy", "blur"] {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DialComp { dial: DialState::new(), rect, deg: 90.0, node });
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let hits = assembly.hits;
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let send = |comps: &mut Components<DialComp>, shell: &mut WindowShell<(), (), u8, u8>, phase, t| {
            let ev = PointerEvent::from_source(mouse, phase, [14.0, 26.0], vp, t).with_device_ns(t);
            dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
        };
        let _ = send(&mut comps, &mut shell, PointerPhase::Down, 10 * ms);
        let _ = send(&mut comps, &mut shell, PointerPhase::Up, 20 * ms);
        if case == "copy" {
            let k = text_key(0x63, "", true, false);
            let _ = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::Key(&k, crate::KeyPhase::Down(None)));
        } else {
            let _ = comps.set_focus(Some(other));
            let _ = comps.route_input(&1, &mut (), None, Rect::ZERO, ComponentInput::FocusLost(node));
        }
        let _ = send(&mut comps, &mut shell, PointerPhase::Down, 80 * ms);
        let up2 = send(&mut comps, &mut shell, PointerPhase::Up, 90 * ms);
        assert!(
            !up2.iter().any(|o| matches!(o, DialOutcome::DoubleTapReset { .. })),
            "{case} while idle dial is seeded must clear dial double-click: {up2:?}"
        );
    }
}

#[test]
fn outside_numeric_label_release_does_not_seed_double_click() {
    use crate::*;
    use crate::widget::number_field::{NumberFieldPolicy, NumericControlsState, NumericTarget};
    #[derive(Clone)]
    struct Pol;
    impl NumberFieldPolicy for Pol {
        fn parse(&self, text: &str) -> Option<f64> { text.parse().ok() }
        fn edit_text(&self, v: f64) -> String { format!("{v}") }
        fn step(&self, cur: f64, s: f64, _: bool) -> f64 { cur + s }
        fn scrub(&self, cur: f64, px: f64, _: bool) -> f64 { cur + px }
        fn default_value(&self) -> Option<f64> { Some(50.0) }
    }
    struct LabelComp { controls: NumericControlsState<u8, Pol>, rect: Rect }
    impl Component for LabelComp {
        type Key = u8;
        type Target = u8;
        type Msg = NumericControlAction<u8>;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::from(GestureOffers::TAP).with_tap(TapBinding::CONTROL)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(self.rect, None, 1);
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            self.controls.pointer(ev, 1.0, || hit.map(|_| NumericTarget::Label(1, self.rect, Pol))).unwrap_or_else(Update::ignored)
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let rect = Rect::new(20.0, 20.0, 80.0, 24.0);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(LabelComp { controls: NumericControlsState::new(), rect });
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |phase, pos, t| {
        let ev = PointerEvent::from_source(mouse, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
    };
    let inside = [60.0, 42.0];
    let outside = [60.0, 46.0];
    let _ = send(PointerPhase::Down, inside, 10 * ms);
    let _ = send(PointerPhase::Move, outside, 15 * ms);
    let u1 = send(PointerPhase::Up, outside, 20 * ms);
    assert!(u1.is_empty(), "releasing outside label rect must not emit LabelTap: {u1:?}");
    let _ = send(PointerPhase::Down, inside, 80 * ms);
    let u2 = send(PointerPhase::Up, inside, 90 * ms);
    assert!(
        !u2.iter().any(|a| matches!(a, NumericControlAction::DoubleTapReset { .. })),
        "invalid outside label release must not seed a double-click: {u2:?}"
    );
}

#[test]
fn keyed_tap_seed_clears_when_target_disappears_in_live_mount() {
    use crate::*;
    struct KeyedComp;
    impl Component for KeyedComp {
        type Key = u8;
        type Target = (MountId, u8);
        type Msg = u8;
        type BuildCtx<'a> = bool;
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn target_mount(target: &(MountId, u8)) -> Option<MountId> { Some(target.0) }
        fn gesture_offers(_: &(), _: &(MountId, u8), _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::tap(TapBinding::CONTROL.keyed(777))
        }
        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, (MountId, u8), u8>) {
            let show_item = *inputs.current_frame();
            let mount = paint.mount_id(&1).unwrap();
            paint.hit_raw(Rect::new(0.0, 0.0, 200.0, 200.0), None, (mount, 0));
            if show_item {
                paint.hit_raw(Rect::new(20.0, 20.0, 60.0, 30.0), None, (mount, 1));
            }
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<(MountId, u8), u8>>, _: Rect, input: ComponentInput<'_, (MountId, u8), u8>) -> Update<u8> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            match ev.phase {
                PointerPhase::Down => if ev.is_double_click() { Update::intent(ev.click_count()) } else { Update::consumed().with_capture() },
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                PointerPhase::Move => Update::consumed(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let f1 = PointerSource::Touch { id: 1 };
    let f2 = PointerSource::Touch { id: 2 };
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(KeyedComp);
    let build = |comps: &mut Components<KeyedComp>, show: bool| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&show, vp, 1.0, &mut assembly.splice_target());
        assembly.hits
    };
    let hits1 = build(&mut comps, true);
    let dummy = (MountId::new(WidgetId::next(), MountGeneration::INITIAL), 99);
    let mut shell: WindowShell<(), (), (MountId, u8), u8> = WindowShell::new(0, 0, [dummy; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let _ = { let __ev = PointerEvent::from_source(f1, PointerPhase::Down, [40.0, 35.0], vp, 10 * ms).with_device_ns(10 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let _ = { let __ev = PointerEvent::from_source(f1, PointerPhase::Up, [40.0, 35.0], vp, 20 * ms).with_device_ns(20 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let baseline = { let __ev = PointerEvent::from_source(f2, PointerPhase::Down, [40.0, 35.0], vp, 80 * ms).with_device_ns(80 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) }.intents_vec();
    let _ = { let __ev = PointerEvent::from_source(f2, PointerPhase::Up, [40.0, 35.0], vp, 90 * ms).with_device_ns(90 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(baseline, vec![2], "keyed target must pair when target stays live");

    let _ = { let __ev = PointerEvent::from_source(f1, PointerPhase::Down, [40.0, 35.0], vp, 500 * ms).with_device_ns(500 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let _ = { let __ev = PointerEvent::from_source(f1, PointerPhase::Up, [40.0, 35.0], vp, 510 * ms).with_device_ns(510 * ms); let __press = hits1.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let _ = build(&mut comps, false);
    let hits3 = build(&mut comps, true);
    let d2 = { let __ev = PointerEvent::from_source(f2, PointerPhase::Down, [40.0, 35.0], vp, 570 * ms).with_device_ns(570 * ms); let __press = hits3.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) }.intents_vec();
    assert!(d2.is_empty(), "keyed tap seed must clear when its hit target disappears even if mount stays live: {d2:?}");
}

#[test]
fn gesture_group_transform_accumulates_reduced_motion_before_claiming() {
    use crate::*;
    use contact_gestures::Intent;
    struct TransformRig;
    impl Component for TransformRig {
        type Key = u8;
        type Target = u8;
        type Msg = (Intent, PointerPhase, bool);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::gestures(GestureOffers::TRANSFORM | GestureOffers::MULTI_TAP)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 400.0, 400.0), None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            match input {
                ComponentInput::ContactGesture(g) => Update::intent((g.intent, g.phase, g.first)),
                _ => Update::ignored(),
            }
        }
    }
    let vp = [400.0, 400.0];
    let ms = 1_000_000u64;
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.set_gesture_policy(contact_gestures::Policy::logical(1.0));
    comps.push(TransformRig);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |id, phase, pos, t| {
        let ev = PointerEvent::touch(id, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
    };
    assert!(send(1, PointerPhase::Down, [100.0, 100.0], 10 * ms).is_empty());
    assert!(send(2, PointerPhase::Down, [300.0, 100.0], 11 * ms).is_empty());
    assert!(send(2, PointerPhase::Move, [312.0, 100.0], 20 * ms).is_empty(), "12 pt on one finger is 6 pt pan/zoom and stays pending");
    assert_eq!(send(2, PointerPhase::Move, [317.0, 100.0], 30 * ms), vec![(Intent::Transform, PointerPhase::Move, true)]);
    assert_eq!(send(1, PointerPhase::Up, [100.0, 100.0], 40 * ms), vec![]);
    assert_eq!(send(2, PointerPhase::Move, [325.0, 100.0], 50 * ms), vec![(Intent::Transform, PointerPhase::Move, false)]);
    assert_eq!(send(2, PointerPhase::Up, [325.0, 100.0], 60 * ms), vec![(Intent::Transform, PointerPhase::Up, false)]);
}

#[test]
fn exclusive_touch_ignores_second_finger_while_ordinary_controls_and_chords_keep_working() {
    use crate::*;
    use accesskit::NodeId;
    use contact_gestures::Intent;
    const RAIL: u8 = 1;
    const SIBLING: u8 = 2;
    const LAYER_ROW: u8 = 3;
    const FOCUS_NODE: NodeId = NodeId(501);
    const FALLBACK_NODE: NodeId = NodeId(502);

    #[derive(Default)]
    struct Rig {
        events: Vec<(u8, &'static str)>,
    }
    impl Component for Rig {
        type Key = u8;
        type Target = u8;
        type Msg = Intent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                RAIL | SIBLING => LeafOffers::gestures(GestureOffers::direct_surface()),
                LAYER_ROW => LeafOffers::gestures(GestureOffers::TAP | GestureOffers::MULTI_TAP),
                _ => LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.with_exclusive_touch(|paint| {
                paint.hit_raw(Rect::new(0.0, 0.0, 60.0, 200.0), None, RAIL);
            });
            paint.hit_raw(Rect::new(80.0, 0.0, 60.0, 60.0), None, SIBLING);
            paint.hit_raw(Rect::new(160.0, 0.0, 200.0, 200.0), None, LAYER_ROW);
            paint.register_focus(crate::FocusEntry {
                node: FOCUS_NODE,
                mount: paint.mount_id(&1).unwrap(),
                part_key: 0,
                scope: crate::FocusScopeId::ROOT,
                takes_text: false,
                takes_space: false,
                scroll_reveal: None,
            });
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let t = hit.map_or(0, |h| h.target);
            match input {
                ComponentInput::Pointer(ev, _) => {
                    let label = match ev.phase {
                        PointerPhase::Down => "down",
                        PointerPhase::Move => "move",
                        PointerPhase::Up => "up",
                        _ => "other",
                    };
                    self.events.push((t, label));
                    if ev.phase == PointerPhase::Down && matches!(t, RAIL | SIBLING) {
                        Update::consumed().with_capture()
                    } else {
                        Update::consumed()
                    }
                }
                ComponentInput::ContactGesture(g) if g.phase == PointerPhase::Up => Update::intent(g.intent),
                _ => Update::ignored(),
            }
        }
    }

    let vp = [400.0, 300.0];
    let ms = 1_000_000u64;
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.set_fallback_focus(Some(FALLBACK_NODE));
    comps.push(Rig::default());
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    comps.set_focus_with_modality(Some(FOCUS_NODE), true);
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let show_tooltip = |shell: &mut WindowShell<(), (), u8, u8>, t| {
        assert!(shell.open_tooltip(RAIL, "rail".into(), Rect::new(0.0, 0.0, 20.0, 20.0), &style, t));
    };
    let send = |comps: &mut Components<Rig>, shell: &mut WindowShell<(), (), u8, u8>, id, phase, pos, t| {
        let ev = PointerEvent::touch(id, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
    };

    show_tooltip(&mut shell, 5 * ms);
    assert!(send(&mut comps, &mut shell, 1, PointerPhase::Down, [30.0, 50.0], 10 * ms).is_empty());
    assert!(!shell.popups.has_active_tooltip(), "primary touch Down on exclusive rail closes tooltip");
    comps.set_focus_with_modality(Some(FOCUS_NODE), true);
    show_tooltip(&mut shell, 15 * ms);
    assert!(send(&mut comps, &mut shell, 2, PointerPhase::Down, [110.0, 30.0], 20 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 2, PointerPhase::Down, [380.0, 280.0], 25 * ms).is_empty());
    assert!(shell.popups.has_active_tooltip(), "extra touch while exclusive rail holds capture must preserve pointer chrome");
    assert_eq!(comps.focused_node(), Some(FOCUS_NODE), "extra touch must not move focus to fallback");
    assert!(comps.focus_visible(), "extra touch must not clear focus_visible");
    assert!(send(&mut comps, &mut shell, 1, PointerPhase::Move, [30.0, 90.0], 30 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 2, PointerPhase::Up, [110.0, 30.0], 35 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 1, PointerPhase::Up, [30.0, 90.0], 40 * ms).is_empty());
    assert_eq!(
        comps.get(&1).unwrap().events,
        vec![(RAIL, "down"), (RAIL, "move"), (RAIL, "up")],
        "sibling must receive no events while exclusive rail holds touch capture",
    );

    assert!(shell.popups.has_active_tooltip(), "tooltip remains open until next non-exclusive press");
    assert!(send(&mut comps, &mut shell, 10, PointerPhase::Down, [110.0, 30.0], 60 * ms).is_empty());
    assert!(!shell.popups.has_active_tooltip());
    show_tooltip(&mut shell, 65 * ms);
    assert!(send(&mut comps, &mut shell, 11, PointerPhase::Down, [380.0, 280.0], 70 * ms).is_empty());
    assert!(!shell.popups.has_active_tooltip(), "ordinary non-exclusive control keeps existing routing for extra touches");
    assert!(send(&mut comps, &mut shell, 11, PointerPhase::Up, [380.0, 280.0], 75 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 10, PointerPhase::Up, [110.0, 30.0], 80 * ms).is_empty());

    assert!(send(&mut comps, &mut shell, 3, PointerPhase::Down, [180.0, 50.0], 100 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 4, PointerPhase::Down, [240.0, 50.0], 110 * ms).is_empty());
    assert!(send(&mut comps, &mut shell, 3, PointerPhase::Up, [180.0, 50.0], 140 * ms).is_empty());
    assert_eq!(send(&mut comps, &mut shell, 4, PointerPhase::Up, [240.0, 50.0], 150 * ms), vec![Intent::Tap(2)]);

    for (start, drift, expected) in [(1_000, 12.0, vec![Intent::Tap(2)]), (2_000, 20.0, vec![])] {
        let (a, b) = ([180.0, 50.0], [240.0, 50.0]);
        for (id, phase, pos, at) in [
            (5, PointerPhase::Down, a, 0), (6, PointerPhase::Down, b, 10),
            (5, PointerPhase::Move, [a[0], a[1] + drift], 30), (6, PointerPhase::Move, [b[0], b[1] + drift], 32),
            (5, PointerPhase::Up, [a[0], a[1] + drift], 60),
        ] { assert!(send(&mut comps, &mut shell, id, phase, pos, (start + at) * ms).is_empty()); }
        assert_eq!(send(&mut comps, &mut shell, 6, PointerPhase::Up, [b[0], b[1] + drift], (start + 70) * ms), expected, "{drift} pt drift with no pinch on offer");
    }
}

#[test]
fn a_lift_says_where_its_second_tap_counts_and_an_axis_control_pairs_along_that_axis() {
    use crate::*;
    struct Rail;
    impl Component for Rail {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, Option<SecondTap>);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::gestures(GestureOffers::direct_surface()).with_tap(TapBinding::CONTROL.within(20.0, 20.0).along(GestureAxis::Vertical))
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 200.0, 200.0), None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            match ev.phase {
                PointerPhase::Up => Update::intent((ev.click_count(), ev.second_tap())).with_release(),
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                PointerPhase::Move => { assert_eq!(ev.second_tap(), None); Update::consumed() }
            }
        }
    }

    let (vp, ms) = ([200.0, 200.0], 1_000_000u64);
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    for (s1, s2) in [(PointerSource::Touch { id: 1 }, PointerSource::Touch { id: 2 }), (PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }), (mouse, mouse)] {
        let lifts = |presses: &[(PointerSource, [f32; 2], f32, u64)]| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Rail);
            let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
            let hits = assembly.hits;
            let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
            let (mut now, mut out) = (0, Vec::new());
            for &(source, pos, travel, held) in presses {
                let end = [pos[0], pos[1] + travel];
                for (phase, at, after) in [(PointerPhase::Down, pos, 80), (PointerPhase::Move, end, 8), (PointerPhase::Up, end, held)] {
                    now += after * ms;
                    let ev = PointerEvent::from_source(source, phase, at, vp, now).with_device_ns(now);
                    out.extend(dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec());
                }
            }
            out
        };
        let at = [40.0, 100.0];
        let first = lifts(&[(s1, at, 0.0, 16)]);
        let [(1, Some(spot))] = first[..] else { panic!("{s1:?}: a tap waits for a second one: {first:?}") };
        assert_eq!((spot.at, spot.reach), (at, 20.0));
        assert_eq!(lifts(&[(s1, at, 0.0, 16), (s2, [150.0, 118.0], 0.0, 16)])[1], (2, None), "{s1:?}: far across the axis still pairs");
        assert_eq!(lifts(&[(s1, at, 0.0, 16), (s2, [40.0, 122.0], 0.0, 16)])[1].0, 1, "{s1:?}: past the reach along the axis is a new tap");
        assert_eq!(lifts(&[(s1, at, 40.0, 16)])[0].1, None, "{s1:?}: a drag waits for nothing");
        assert_eq!(lifts(&[(s1, at, 0.0, 450)])[0].1, None, "{s1:?}: a held press waits for nothing");
    }
}

#[test]
fn held_press_past_policy_hold_ns_does_not_seed_double_tap() {
    use crate::*;
    struct Knob;
    impl Component for Knob {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::gestures(GestureOffers::direct_surface()).with_tap(TapBinding::CONTROL)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 100.0, 100.0), None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            if ev.is_double_click() {
                return Update::intent(ev.click_count()).with_release();
            }
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                PointerPhase::Move => Update::consumed(),
            }
        }
    }

    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let policy = contact_gestures::Policy { hold_ms: 400, double_tap_ms: 300, slop: 8.0 };
    for (label, s1, s2) in [
        ("touch", PointerSource::Touch { id: 1 }, PointerSource::Touch { id: 2 }),
        ("pen", PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }),
        ("mouse", PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }),
    ] {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_gesture_policy(policy);
        comps.push(Knob);
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let hits = assembly.hits;
        let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let mut send = |source, phase, t| {
            let ev = PointerEvent::from_source(source, phase, [50.0, 50.0], vp, t).with_device_ns(t);
            dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
        };

        assert!(send(s1, PointerPhase::Down, 100 * ms).is_empty());
        assert!(send(s1, PointerPhase::Up, 500 * ms).is_empty());
        let d2 = send(s2, PointerPhase::Down, 580 * ms);
        let u2 = send(s2, PointerPhase::Up, 600 * ms);
        assert!(d2.is_empty() && u2.is_empty(), "{label}: press held to hold_ns must not seed double-tap: d2={d2:?} u2={u2:?}");

        assert!(send(s1, PointerPhase::Down, 1_000 * ms).is_empty());
        assert!(send(s1, PointerPhase::Up, 1_399 * ms).is_empty());
        let d2 = send(s2, PointerPhase::Down, 1_480 * ms);
        let u2 = send(s2, PointerPhase::Up, 1_500 * ms);
        let combined: Vec<u8> = d2.into_iter().chain(u2).collect();
        assert_eq!(combined, vec![2], "{label}: press lifted just under hold_ns must still double-tap");
    }
}

#[test]
fn sibling_live_clips_do_not_erase_declared_motion_damage() {
    use crate::motion::{DeclaredLiveTranslation, DeclaredTranslation};
    use crate::paint::PaintCtx;
    use crate::style::MotionTokens;
    use crate::{AnimProp, Transition};
    use ctk_scene::Radii;

    let clip_a = Rect::new(0.0, 0.0, 100.0, 100.0);
    let clip_b = Rect::new(200.0, 0.0, 100.0, 100.0);
    let inner_a = Rect::new(20.0, 20.0, 40.0, 40.0);
    let mut builder = SubtreeBuilder::<u8, u8>::new(
        [400.0, 200.0],
        1.0,
        false,
        crate::InteractionSnapshot::empty(),
        ctk_scene::CornerCurve::SQUIRCLE,
    );
    let pool = crate::StableTransformPool::<u64>::new();
    let (tx_a, tx_live, tx_nested) = (pool.id_for(1), pool.id_for(2), pool.id_for(3));
    {
        let mut ctx = PaintCtx::from_builder(&mut builder);
        ctx.with_live_clip(11, clip_a, Radii::ZERO, |ctx| {
            ctx.declare_translation(DeclaredTranslation {
                key: 1,
                transform: tx_a,
                from: [0.0, 0.0],
                to: [20.0, 0.0],
                damage: Rect::new(10.0, 10.0, 80.0, 80.0),
                transition: Transition::new(AnimProp::Opacity, MotionTokens::DEFAULT.ease_out, MotionTokens::DEFAULT.emphasized),
                started_ns: 0,
            });
            ctx.declare_live_translation(DeclaredLiveTranslation {
                key: 2,
                transform: tx_live,
                base: [0.0, 0.0],
                scale: [1.0, 0.0],
                damage: Rect::new(10.0, 10.0, 80.0, 80.0),
            });
            ctx.with_live_clip(13, inner_a, Radii::ZERO, |ctx| {
                ctx.declare_translation(DeclaredTranslation {
                    key: 3,
                    transform: tx_nested,
                    from: [0.0, 0.0],
                    to: [10.0, 0.0],
                    damage: Rect::new(0.0, 0.0, 100.0, 100.0),
                    transition: Transition::new(AnimProp::Opacity, MotionTokens::DEFAULT.ease_out, MotionTokens::DEFAULT.emphasized),
                    started_ns: 0,
                });
            });
        });
        ctx.with_live_clip(12, clip_b, Radii::ZERO, |_ctx| {});
    }
    let subtree = builder.finish(1, None, Rect::new(0.0, 0.0, 400.0, 200.0), false, |_| 1);
    let live_clips = vec![
        (11, clip_a, Radii::ZERO, [0.0, 0.0]),
        (12, clip_b, Radii::ZERO, [0.0, 0.0]),
        (13, inner_a, Radii::ZERO, [0.0, 0.0]),
    ];
    let mut assembly = crate::SceneAssembly::<u8, u8>::new(
        TransformTree::new(),
        [400.0, 200.0],
        1.0,
        0.0,
        ctk_scene::CornerCurve::SQUIRCLE,
    );
    let _ = subtree.splice_into_with_clips(
        [0.0, 0.0],
        false,
        true,
        &live_clips,
        &mut assembly.splice_target(),
        |_| 1,
        |_| None,
    );
    let mut last_scalars = Vec::new();
    subtree.apply_live_translations(
        [0.0, 0.0],
        &live_clips,
        &mut last_scalars,
        |k| (k == 2).then_some(15.0),
        &mut assembly.splice_target(),
    );

    assert_eq!(assembly.declared_translations[0].damage, Rect::new(10.0, 10.0, 80.0, 80.0));
    assert_eq!(assembly.declared_translations[1].damage, inner_a);
    assert_eq!(assembly.damage, vec![Rect::new(10.0, 10.0, 80.0, 80.0)]);
}

#[test]
fn control_tap_with_drag_or_scroll_offers_defers_touch_double_tap_to_release() {
    use crate::*;
    struct TwoControls;
    impl Component for TwoControls {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, PointerPhase, u8);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                1 => LeafOffers::gestures(GestureOffers::TAP | GestureOffers::drag(DragClaim::Horizontal)).with_tap(TapBinding::CONTROL),
                _ => LeafOffers::gestures(GestureOffers::TAP).with_tap(TapBinding::CONTROL),
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 100.0, 40.0), None, 1);
            paint.hit_raw(Rect::new(0.0, 60.0, 100.0, 40.0), None, 2);
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            let target = hit.map_or(0, |h| h.target);
            if ev.is_double_click() {
                return Update::intent((target, ev.phase, ev.click_count())).with_release();
            }
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(TwoControls);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |source, phase, pos, t| {
        let ev = PointerEvent::from_source(source, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ()).intents_vec()
    };
    let t1 = PointerSource::Touch { id: 1 };
    let t2 = PointerSource::Touch { id: 2 };
    assert!(send(t1, PointerPhase::Down, [50.0, 20.0], 100 * ms).is_empty());
    assert!(send(t1, PointerPhase::Up, [50.0, 20.0], 115 * ms).is_empty());
    assert!(send(t2, PointerPhase::Down, [50.0, 20.0], 175 * ms).is_empty(), "drag-capable control defers touch double-tap to release");
    assert_eq!(send(t2, PointerPhase::Up, [50.0, 20.0], 190 * ms), vec![(1, PointerPhase::Up, 2)]);

    assert!(send(t1, PointerPhase::Down, [50.0, 20.0], 1_000 * ms).is_empty());
    assert!(send(t1, PointerPhase::Up, [50.0, 20.0], 1_015 * ms).is_empty());
    assert!(send(t2, PointerPhase::Down, [50.0, 20.0], 1_075 * ms).is_empty());
    assert!(send(t2, PointerPhase::Move, [90.0, 20.0], 1_090 * ms).is_empty());
    assert!(send(t2, PointerPhase::Up, [90.0, 20.0], 1_105 * ms).is_empty(), "second touch press that drags never double-taps");

    assert!(send(t1, PointerPhase::Down, [50.0, 80.0], 2_000 * ms).is_empty());
    assert!(send(t1, PointerPhase::Up, [50.0, 80.0], 2_015 * ms).is_empty());
    assert_eq!(send(t2, PointerPhase::Down, [50.0, 80.0], 2_075 * ms), vec![(2, PointerPhase::Down, 2)], "non-drag tap control keeps UpToDown");
    assert!(send(t2, PointerPhase::Up, [50.0, 80.0], 2_090 * ms).is_empty());
}

#[test]
fn yielding_or_scrollable_child_defers_touch_double_tap_to_release_even_with_tooltip_hold() {
    use crate::hit::{HitEntry, HitTargeting, ScrollViewportMark as M};
    use crate::*;
    const VP_TARGET: u8 = 1;
    const YIELD_LABEL: u8 = 2;
    const TOOLTIP_YIELD_LABEL: u8 = 3;
    const PLAIN_IN_SCROLL: u8 = 4;
    const STANDALONE_TAP: u8 = 5;
    const SCROLL_KEY: crate::widget::scrollbar::ScrollAreaKey = crate::widget::scrollbar::ScrollAreaKey(77);

    struct ScrollAndLabels {
        scroll: ScrollView,
    }
    impl Component for ScrollAndLabels {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, PointerPhase, u8);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = crate::widget::scrollbar::ScrollBinding;
        fn key(&self) -> u8 { 1 }
        fn holds_for_tooltip(_: &Self::EventCtx<'_>, target: &u8) -> bool { *target == TOOLTIP_YIELD_LABEL }
        fn scroll_area(ctx: &Self::EventCtx<'_>, target: &u8) -> Option<crate::widget::scrollbar::ScrollBinding> {
            (*target == VP_TARGET).then_some(*ctx)
        }
        fn scroll_view<'a>(&'a mut self, _: &mut Self::EventCtx<'_>, target: &u8) -> Option<&'a mut ScrollView> {
            (*target == VP_TARGET).then_some(&mut self.scroll)
        }
        fn gesture_offers(_: &Self::EventCtx<'_>, target: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                YIELD_LABEL | TOOLTIP_YIELD_LABEL => LeafOffers::gestures(GestureOffers::TAP_YIELDING_DRAGS).with_tap(TapBinding::CONTROL),
                PLAIN_IN_SCROLL | STANDALONE_TAP => LeafOffers::gestures(GestureOffers::TAP).with_tap(TapBinding::CONTROL),
                _ => LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut Self::EventCtx<'_>, hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            let target = hit.map_or(0, |h| h.target);
            if ev.is_double_click() {
                return Update::intent((target, ev.phase, ev.click_count())).with_release();
            }
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }
    let vp = [200.0, 260.0];
    let ms = 1_000_000u64;
    let mut tree = ctk_scene::ScrollTree::default();
    let scroll_id = tree.push(ctk_scene::ScrollNode {
        offset: ctk_scene::SyncedScrollOffset::new([0.0, 0.0]),
        content_size: ctk_scene::Size::new(200.0, 420.0),
        viewport_size: ctk_scene::Size::new(200.0, 180.0),
        transform: ctk_scene::TransformId::ROOT,
    });
    let binding = crate::widget::scrollbar::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id,
        transform_id: ctk_scene::TransformId::ROOT,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 180.0),
        max_scroll_y: 240.0,
        axis: GestureAxis::Vertical,
    };
    let mk = |parent, rect, sid, mark, target| HitEntry {
        parent, rect, radii: ctk_scene::Radii::ZERO, mask: None, window_part: None,
        pointer_filter: ctk_scene::HitPointerFilter::All, exclusive_touch: false,
        shape: ctk_scene::ShapeKind::Squircle, cursor: ctk_scene::CursorIcon::Default.into(),
        opaque: true, scroll_id: sid, scroll_viewport: mark, targeting: HitTargeting::Any, surface: None, steer: None, target,
    };
    let entries = vec![
        mk(None, Rect::new(0.0, 0.0, 200.0, 180.0), Some(scroll_id), M::Overflowing, VP_TARGET),
        mk(Some(0), Rect::new(0.0, 0.0, 200.0, 50.0), Some(scroll_id), M::None, YIELD_LABEL),
        mk(Some(0), Rect::new(0.0, 60.0, 200.0, 50.0), Some(scroll_id), M::None, TOOLTIP_YIELD_LABEL),
        mk(Some(0), Rect::new(0.0, 120.0, 200.0, 50.0), Some(scroll_id), M::None, PLAIN_IN_SCROLL),
        mk(None, Rect::new(0.0, 200.0, 200.0, 50.0), None, M::None, STANDALONE_TAP),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 1, |_| None);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(ScrollAndLabels { scroll: ScrollView::new(SCROLL_KEY) });
    let mut shell: WindowShell<(), crate::widget::scrollbar::ScrollBinding, u8, u8> =
        WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |source, phase, pos, t| {
        let ev = PointerEvent::from_source(source, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| binding).intents_vec()
    };
    let t1 = PointerSource::Touch { id: 1 };
    let t2 = PointerSource::Touch { id: 2 };
    for (idx, (target, y)) in [(YIELD_LABEL, 25.0), (TOOLTIP_YIELD_LABEL, 85.0), (PLAIN_IN_SCROLL, 145.0)].into_iter().enumerate() {
        let base = (idx as u64 + 1) * 5_000 * ms;
        assert!(send(t1, PointerPhase::Down, [60.0, y], base).is_empty());
        assert!(send(t1, PointerPhase::Up, [60.0, y], base + 20 * ms).is_empty());
        assert!(send(t2, PointerPhase::Down, [60.0, y], base + 80 * ms).is_empty(), "target {target}: defers touch double-tap to release");
        assert!(send(t2, PointerPhase::Move, [60.0, y - 40.0], base + 100 * ms).is_empty());
        assert!(send(t2, PointerPhase::Up, [60.0, y - 40.0], base + 120 * ms).is_empty(), "target {target}: vertical drag scrolls instead of double-tapping");

        let clean = base + 2_000 * ms;
        assert!(send(t1, PointerPhase::Down, [60.0, y], clean).is_empty());
        assert!(send(t1, PointerPhase::Up, [60.0, y], clean + 20 * ms).is_empty());
        assert!(send(t2, PointerPhase::Down, [60.0, y], clean + 80 * ms).is_empty(), "target {target}: clean pair does not fire on Down");
        assert_eq!(send(t2, PointerPhase::Up, [60.0, y], clean + 100 * ms), vec![(target, PointerPhase::Up, 2)], "target {target}: clean pair fires once on Up");

        let cancel = base + 3_500 * ms;
        assert!(send(t1, PointerPhase::Down, [60.0, y], cancel).is_empty());
        assert!(send(t1, PointerPhase::Up, [60.0, y], cancel + 20 * ms).is_empty());
        assert!(send(t2, PointerPhase::Down, [60.0, y], cancel + 80 * ms).is_empty());
        assert!(send(t2, PointerPhase::Cancel, [60.0, y], cancel + 100 * ms).is_empty(), "target {target}: cancelled second contact never fires");
    }
    assert!(send(t1, PointerPhase::Down, [60.0, 225.0], 30_000 * ms).is_empty());
    assert!(send(t1, PointerPhase::Up, [60.0, 225.0], 30_020 * ms).is_empty());
    assert_eq!(send(t2, PointerPhase::Down, [60.0, 225.0], 30_080 * ms), vec![(STANDALONE_TAP, PointerPhase::Down, 2)], "plain tap-only control outside scroll keeps UpToDown");
    assert!(send(t2, PointerPhase::Up, [60.0, 225.0], 30_100 * ms).is_empty());
}

#[test]
fn plain_tap_child_under_multi_tap_only_parent_in_fitting_viewport_keeps_up_to_down() {
    use crate::hit::{HitEntry, HitTargeting, ScrollViewportMark as M};
    use crate::*;
    const VP_TARGET: u8 = 1;
    const MULTI_TAP_PARENT: u8 = 2;
    const PLAIN_CHILD: u8 = 3;
    const SCROLL_KEY: crate::widget::scrollbar::ScrollAreaKey = crate::widget::scrollbar::ScrollAreaKey(78);

    struct MultiTapParentWithChild {
        scroll: ScrollView,
    }
    impl Component for MultiTapParentWithChild {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, PointerPhase, u8);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = crate::widget::scrollbar::ScrollBinding;
        fn key(&self) -> u8 { 1 }
        fn scroll_area(ctx: &Self::EventCtx<'_>, target: &u8) -> Option<crate::widget::scrollbar::ScrollBinding> {
            (*target == VP_TARGET).then_some(*ctx)
        }
        fn scroll_view<'a>(&'a mut self, _: &mut Self::EventCtx<'_>, target: &u8) -> Option<&'a mut ScrollView> {
            (*target == VP_TARGET).then_some(&mut self.scroll)
        }
        fn gesture_offers(_: &Self::EventCtx<'_>, target: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                MULTI_TAP_PARENT => GestureOffers::MULTI_TAP.into(),
                PLAIN_CHILD => LeafOffers::gestures(GestureOffers::TAP).with_tap(TapBinding::CONTROL),
                _ => LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut Self::EventCtx<'_>, hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            let target = hit.map_or(0, |h| h.target);
            if ev.is_double_click() {
                return Update::intent((target, ev.phase, ev.click_count())).with_release();
            }
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let mut tree = ctk_scene::ScrollTree::default();
    let scroll_id = tree.push(ctk_scene::ScrollNode {
        offset: ctk_scene::SyncedScrollOffset::new([0.0, 0.0]),
        content_size: ctk_scene::Size::new(200.0, 180.0),
        viewport_size: ctk_scene::Size::new(200.0, 180.0),
        transform: ctk_scene::TransformId::ROOT,
    });
    let binding = crate::widget::scrollbar::ScrollBinding {
        built_offset_y: 0.0,
        scroll_id,
        transform_id: ctk_scene::TransformId::ROOT,
        viewport_rect: Rect::new(0.0, 0.0, 200.0, 180.0),
        max_scroll_y: 0.0,
        axis: GestureAxis::Vertical,
    };
    let mk = |parent, rect, sid, mark, target| HitEntry {
        parent, rect, radii: ctk_scene::Radii::ZERO, mask: None, window_part: None,
        pointer_filter: ctk_scene::HitPointerFilter::All, exclusive_touch: false,
        shape: ctk_scene::ShapeKind::Squircle, cursor: ctk_scene::CursorIcon::Default.into(),
        opaque: true, scroll_id: sid, scroll_viewport: mark, targeting: HitTargeting::Any, surface: None, steer: None, target,
    };
    let entries = vec![
        mk(None, Rect::new(0.0, 0.0, 200.0, 180.0), Some(scroll_id), M::Fitting, VP_TARGET),
        mk(Some(0), Rect::new(0.0, 0.0, 200.0, 120.0), Some(scroll_id), M::None, MULTI_TAP_PARENT),
        mk(Some(1), Rect::new(10.0, 10.0, 180.0, 50.0), Some(scroll_id), M::None, PLAIN_CHILD),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 1, |_| None);
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(MultiTapParentWithChild { scroll: ScrollView::new(SCROLL_KEY) });
    let mut shell: WindowShell<(), crate::widget::scrollbar::ScrollBinding, u8, u8> =
        WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mut send = |source, phase, pos, t| {
        let ev = PointerEvent::from_source(source, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(&mut comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| binding).intents_vec()
    };
    let t1 = PointerSource::Touch { id: 1 };
    let t2 = PointerSource::Touch { id: 2 };
    assert!(send(t1, PointerPhase::Down, [60.0, 35.0], 1_000 * ms).is_empty());
    assert!(send(t1, PointerPhase::Up, [60.0, 35.0], 1_020 * ms).is_empty());
    assert_eq!(
        send(t2, PointerPhase::Down, [60.0, 35.0], 1_080 * ms),
        vec![(PLAIN_CHILD, PointerPhase::Down, 2)],
        "plain TAP child under MULTI_TAP-only parent in fitting viewport keeps UpToDown",
    );
    assert!(send(t2, PointerPhase::Up, [60.0, 35.0], 1_100 * ms).is_empty());
}

#[test]
fn gesture_group_rule_three_withdraws_transform_for_third_finger_and_keeps_opposing_pinch() {
    use crate::*;
    use contact_gestures::Intent;
    struct GroupRig;
    impl Component for GroupRig {
        type Key = u8;
        type Target = u8;
        type Msg = (Intent, PointerPhase, bool);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::gestures(GestureOffers::TRANSFORM | GestureOffers::MULTI_TAP | GestureOffers::SCRUB)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            paint.hit_raw(Rect::new(0.0, 0.0, 600.0, 600.0), None, 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            match input {
                ComponentInput::ContactGesture(g) => Update::intent((g.intent, g.phase, g.first)),
                _ => Update::ignored(),
            }
        }
    }
    let vp = [600.0, 600.0];
    let ms = 1_000_000u64;
    let run = || {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_gesture_policy(contact_gestures::Policy::logical(1.0));
        comps.push(GroupRig);
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        (comps, assembly.hits, shell)
    };
    let step = |comps: &mut Components<GroupRig>, hits: &OwnedHits<u8, u8>, shell: &mut WindowShell<(), (), u8, u8>, id, phase, pos, t| {
        let ev = PointerEvent::touch(id, phase, pos, vp, t).with_device_ns(t);
        dispatch_pointer_event(comps, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ()).intents_vec()
    };

    let (mut comps, hits, mut shell) = run();
    assert!(step(&mut comps, &hits, &mut shell, 1, PointerPhase::Down, [100.0, 200.0], 1_000 * ms).is_empty());
    assert!(step(&mut comps, &hits, &mut shell, 2, PointerPhase::Down, [200.0, 200.0], 1_020 * ms).is_empty());
    assert_eq!(step(&mut comps, &hits, &mut shell, 1, PointerPhase::Move, [180.0, 200.0], 1_100 * ms), vec![(Intent::Transform, PointerPhase::Move, true)]);
    assert_eq!(step(&mut comps, &hits, &mut shell, 2, PointerPhase::Move, [280.0, 200.0], 1_110 * ms), vec![(Intent::Transform, PointerPhase::Move, false)]);
    assert_eq!(
        step(&mut comps, &hits, &mut shell, 3, PointerPhase::Down, [360.0, 200.0], 1_120 * ms),
        vec![(Intent::Transform, PointerPhase::Cancel, false)],
        "third finger within 200 ms cancels Transform winner on Down",
    );
    let mut scrubbed = false;
    for (s, dx) in [-40.0, 0.0, -40.0].into_iter().enumerate() {
        let t = (1_200 + s as u64 * 80) * ms;
        for (id, x) in [(1, 180.0), (2, 280.0), (3, 360.0)] {
            let out = step(&mut comps, &hits, &mut shell, id, PointerPhase::Move, [x + dx, 200.0], t + id * ms);
            assert!(!out.iter().any(|(i, _, _)| *i == Intent::Transform), "no Transform after withdrawal: {out:?}");
            scrubbed |= out.iter().any(|(i, _, _)| *i == Intent::Scrub);
        }
    }
    assert!(scrubbed, "Scrub must win after Transform withdrawal");

    let (mut comps, hits, mut shell) = run();
    step(&mut comps, &hits, &mut shell, 1, PointerPhase::Down, [200.0, 200.0], 1_000 * ms);
    step(&mut comps, &hits, &mut shell, 2, PointerPhase::Down, [400.0, 200.0], 1_020 * ms);
    step(&mut comps, &hits, &mut shell, 1, PointerPhase::Move, [150.0, 200.0], 1_120 * ms);
    step(&mut comps, &hits, &mut shell, 2, PointerPhase::Move, [450.0, 200.0], 1_130 * ms);
    assert!(
        step(&mut comps, &hits, &mut shell, 3, PointerPhase::Down, [300.0, 350.0], 1_165 * ms).is_empty(),
        "grazing third finger during opposing pinch must not cancel Transform winner",
    );
    assert_eq!(
        step(&mut comps, &hits, &mut shell, 1, PointerPhase::Move, [120.0, 200.0], 1_200 * ms),
        vec![(Intent::Transform, PointerPhase::Move, false)],
    );
}

#[test]
fn list_row_and_tile_holds_keep_400ms_and_cancel_at_8pt() {
    use crate::*;
    use contact_gestures::{Axis, Intent};
    const SCROLL: u8 = 1;
    const ROW: u8 = 2;
    const TILE: u8 = 3;
    struct HoldRig;
    impl Component for HoldRig {
        type Key = u8;
        type Target = u8;
        type Msg = (u8, Intent, PointerPhase);
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, ev: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                SCROLL => LeafOffers::gestures(GestureOffers::scroll(Axis::Vertical)),
                ROW => LeafOffers::from(GestureOffers::list_row(ev.source, true)),
                TILE => LeafOffers::gestures(Pickup::Hold.offers()),
                _ => LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            let container = paint.begin_hit_container(SCROLL);
            paint.hit(Rect::new(0.0, 0.0, 200.0, 200.0), SCROLL);
            paint.hit(Rect::new(0.0, 0.0, 200.0, 60.0), ROW);
            paint.hit(Rect::new(0.0, 80.0, 60.0, 60.0), TILE);
            paint.end_hit_container(container);
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Self::Msg> {
            match input {
                ComponentInput::LongPress(_) => Update::intent((hit.map_or(0, |h| h.target), Intent::Hold, PointerPhase::Down)),
                ComponentInput::Pointer(ev, _) if ev.gesture.is_some() => {
                    Update::intent((hit.map_or(0, |h| h.target), ev.gesture.unwrap(), ev.phase))
                }
                _ => Update::ignored(),
            }
        }
    }
    let vp = [200.0, 200.0];
    let ms = 1_000_000u64;
    let setup = || {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_gesture_policy(contact_gestures::Policy::logical(1.0));
        comps.push(HoldRig);
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let shell: WindowShell<(), (), u8, u8> = WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        (comps, assembly.hits, shell)
    };
    for (target, start, shift, label) in [
        (ROW, [40.0, 30.0], [8.0, 0.0], "list row"),
        (TILE, [30.0, 110.0], [0.0, 8.0], "tile"),
    ] {
        let (mut comps, hits, mut shell) = setup();
        let down = PointerEvent::touch(1, PointerPhase::Down, start, vp, 1_000 * ms).with_device_ns(1_000 * ms);
        assert!(dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| ()).intents_vec().is_empty());
        assert!(comps.tick_gesture(&mut (), 1_399 * ms).is_empty(), "{label}: no hold at 399 ms");
        let fired = comps.tick_gesture(&mut (), 1_400 * ms);
        assert_eq!(fired.len(), 1, "{label}: single hold fires at 400 ms");
        assert_eq!(fired[0].source, PointerSource::Touch { id: 1 });
        assert_eq!(
            fired[0].update.intents_vec(),
            vec![(target, Intent::Hold, PointerPhase::Down)],
            "{label}: hold fires at 400 ms",
        );

        let (mut comps, hits, mut shell) = setup();
        let down = PointerEvent::touch(2, PointerPhase::Down, start, vp, 1_000 * ms).with_device_ns(1_000 * ms);
        dispatch_pointer_event(&mut comps, hits.resolve_press(down.pos, &[], Some(down.source)), &mut shell, down, |_, _| ());
        let moved = PointerEvent::touch(2, PointerPhase::Move, [start[0] + shift[0], start[1] + shift[1]], vp, 1_050 * ms).with_device_ns(1_050 * ms);
        dispatch_pointer_event(&mut comps, hits.resolve_press(moved.pos, &[], Some(moved.source)), &mut shell, moved, |_, _| ());
        assert!(comps.tick_gesture(&mut (), 1_400 * ms).is_empty(), "{label}: 8 pt move cancels hold at 400 ms");
        assert!(comps.tick_gesture(&mut (), 1_900 * ms).is_empty(), "{label}: 8 pt move never restarts hold");
    }
}

#[test]
fn an_interrupted_drag_drops_a_value_and_puts_anything_else_back() {
    use crate::*;
    const RAIL: u8 = 1;
    const TILE: u8 = 2;
    const DIAL: u8 = 3;
    const EDGE: u8 = 4;

    #[derive(Default)]
    struct Rig { ended: Vec<(u8, PointerPhase, [f32; 2])> }
    impl Component for Rig {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, event: &PointerEvent, _: Rect) -> LeafOffers {
            match *target {
                RAIL => GestureOffers::yielding_in_scroll(event.source, GestureOffers::TAP | GestureOffers::adjust(DragClaim::Vertical)).into(),
                TILE => (GestureOffers::TAP | GestureOffers::drag(DragClaim::Both)).into(),
                EDGE => GestureOffers::direct_slider(GestureAxis::Vertical).into(),
                _ => GestureOffers::direct_surface().into(),
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, paint: &mut PaintCtx<'_, u8, u8>) {
            for target in [RAIL, TILE, DIAL, EDGE] {
                paint.hit(Rect::new(f32::from(target) * 100.0, 0.0, 80.0, 200.0), target);
            }
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let (Some(hit), ComponentInput::Pointer(event, _)) = (hit, input) else { return Update::ignored() };
            match event.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Up | PointerPhase::Cancel => {
                    self.ended.push((hit.target, event.phase, event.pos));
                    Update::consumed().with_release()
                }
                _ => Update::consumed(),
            }
        }
    }

    let vp = [500.0, 300.0];
    let run = |target: u8, travel: [f32; 2]| {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Rig::default());
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let from = [f32::from(target) * 100.0 + 40.0, 100.0];
        let to = [from[0] + travel[0], from[1] + travel[1]];
        for (at, (phase, pos)) in [(PointerPhase::Down, from), (PointerPhase::Move, to), (PointerPhase::Cancel, [0.0, 0.0])].into_iter().enumerate() {
            let now = (at as u64 + 1) * 16_000_000;
            let event = PointerEvent::touch(7, phase, pos, vp, now).with_device_ns(now);
            let _ = comps.route_pointer(&mut (), &assembly.hits, event);
        }
        assert!(!comps.has_capture());
        let ended = comps.get(&1).unwrap().ended.clone();
        assert!(ended.iter().all(|(owner, phase, pos)| *owner == target && (*phase == PointerPhase::Cancel || *pos == to)));
        ended.into_iter().map(|(_, phase, _)| phase).collect::<Vec<_>>()
    };

    assert_eq!(run(RAIL, [0.0, -60.0]), [PointerPhase::Up]);
    assert_eq!(run(EDGE, [0.0, -60.0]), [PointerPhase::Up]);
    assert_eq!(run(EDGE, [64.0, -32.0]), [PointerPhase::Up], "a diagonal rail drag");
    assert_eq!(run(DIAL, [30.0, 0.0]), [PointerPhase::Up]);
    assert_eq!(run(RAIL, [0.0, 0.0]), [PointerPhase::Cancel], "a resting finger");
    assert_eq!(run(RAIL, [2.0, 0.0]), [PointerPhase::Cancel], "drift within tap slop");
    assert_eq!(run(TILE, [0.0, -60.0]), [PointerPhase::Cancel], "a tile that was picked up");
}

#[test]
fn paint_ctx_offscreen_keeps_focus_and_a11y_without_drawing_hits_or_changing_transitions() {
    use crate::anim::{AnimProp, Curve, Transition};
    use crate::paint::{MountedControl, MountedFocus, MountedHitShape, PaintCtx, ScrollSpec};
    use crate::style::motion::ControlTransitions;
    use std::time::Duration;
    use crate::{FocusScopeId, FocusScopeKind, GestureAxis, LocalHit, MountGeneration, MountId, StableTransformPool, WidgetId};
    use accesskit::{Node, NodeId, Role};
    use std::cell::RefCell;

    let pool = StableTransformPool::<u64>::new();
    let vp = Rect::new(20.0, 20.0, 200.0, 100.0);
    let visible = Rect::new(24.0, 24.0, 80.0, 24.0);
    let near_offscreen = Rect::new(24.0, 140.0, 80.0, 24.0);
    let far_offscreen = Rect::new(24.0, 420.0, 80.0, 24.0);
    let mount = MountId::new(WidgetId::next(), MountGeneration::INITIAL);
    let vis_hit = LocalHit::probe(mount, 1);
    let near_hit = LocalHit::probe(mount, 2);
    let far_hit = LocalHit::probe(mount, 3);
    let raw_hit = LocalHit::probe(mount, 4);
    let uncond_hit = LocalHit::probe(mount, 5);
    let vis_node = NodeId(10);
    let near_node = NodeId(11);
    let far_node = NodeId(12);
    let anim_key = 777u64;
    let tr = Transition::new(AnimProp::Translation, Curve::Smoothstep, Duration::from_millis(200));

    let transitions = RefCell::new(ControlTransitions::<u8>::new());
    transitions.borrow_mut().set_current_owner(Some(1));
    let start_val = transitions.borrow_mut().resolve_value_for(&1, anim_key, None, 0.0, Some(tr), 0);
    assert_eq!(start_val, 0.0);
    let mid_val = transitions.borrow_mut().resolve_value_for(&1, anim_key, None, 100.0, Some(tr), 100_000_000);
    assert!((mid_val - 0.0).abs() < 1e-3);
    let live_val = transitions.borrow_mut().resolve_value_for(&1, anim_key, None, 100.0, Some(tr), 200_000_000);
    assert!((live_val - 50.0).abs() < 1.0, "pre-offscreen transition is mid-flight at 50: {live_val}");

    let mut tree: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(
        [400.0, 300.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE,
    );
    let (mut cmds_before, mut hits_before, mut clips_before, mut effects_before, mut transforms_before, mut overlays_before, mut layers_before) = (0, 0, 0, 0, 0, 0, 0);
    {
        let mut ctx = PaintCtx::from_builder(&mut tree).with_transitions(&transitions, 200_000_000);
        let scope = FocusScopeId::modal(NodeId(2));
        ctx.with_focus_scope(scope, FocusScopeKind::ModalDialog, |ctx| {
            ctx.with_scroll(
                &pool,
                ScrollSpec { key: 1, viewport: vp, content_height: 600.0, offset_y: 0.0, axis: GestureAxis::Vertical },
                |_, _| LocalHit::probe(mount, 99),
                |ctx, _| {
                    let _ = MountedControl { hit: vis_hit, spec: MountedFocus::Button.control(vis_node, ctk_scene::CursorIcon::Pointer), shape: MountedHitShape::Rect }
                        .bind(ctx, 1, visible, vp);
                    ctx.a11y_owned_scrolled(Some(NodeId(1)), vis_node, 1, visible, vp, || Node::new(Role::Button));
                    ctx.declare(visible).fill(ctk_scene::Color::WHITE).finish();

                    cmds_before = ctx.out.list.commands.len();
                    hits_before = ctx.out.hits.len();
                    clips_before = ctx.out.clips.nodes().len();
                    effects_before = ctx.out.effects.len();
                    transforms_before = ctx.out.transforms.len();
                    overlays_before = ctx.out.overlays.len();
                    layers_before = ctx.out.list.layers.len();

                    let returned = ctx.offscreen(|ctx| {
                        let v = ctx.transition_value(anim_key, 999.0, Some(tr));
                        assert_eq!(v, 999.0);
                        ctx.with_clip(near_offscreen, ctk_scene::Radii::ZERO, |ctx| {
                            ctx.with_opacity(0.5, |ctx| {
                                let layer = ctx.begin_retained_layer();
                                let ov = ctx.begin_overlay();
                                let _ = MountedControl { hit: near_hit, spec: MountedFocus::Button.control(near_node, ctk_scene::CursorIcon::Pointer), shape: MountedHitShape::Rect }
                                    .bind(ctx, 1, near_offscreen, vp);
                                ctx.a11y_owned_scrolled(Some(NodeId(1)), near_node, 1, near_offscreen, vp, || Node::new(Role::Button));
                                ctx.declare(near_offscreen).fill(ctk_scene::Color::WHITE).finish();
                                ctx.hit_unconditional(near_offscreen, uncond_hit);
                                ctx.hit_raw(far_offscreen, None, raw_hit);
                                ctx.hit_raw_cursor(far_offscreen, None, ctk_scene::CursorIcon::Pointer, raw_hit);
                                ctx.set_base_rect(far_offscreen, true);
                                ctx.end_overlay(ov);
                                ctx.end_retained_layer(layer);
                            });
                        });
                        let _ = MountedControl { hit: far_hit, spec: MountedFocus::Button.control(far_node, ctk_scene::CursorIcon::Pointer), shape: MountedHitShape::Rect }
                            .bind(ctx, 1, far_offscreen, vp);
                        ctx.a11y_owned_scrolled(Some(NodeId(1)), far_node, 1, far_offscreen, vp, || Node::new(Role::Button));
                        ctx.declare(far_offscreen).fill(ctk_scene::Color::WHITE).finish();
                        42u32
                    });
                    assert_eq!(returned, 42);
                },
            );
        });
    }

    assert_eq!(tree.list.commands.len(), cmds_before, "offscreen must emit no draw commands");
    assert_eq!(tree.hits.len(), hits_before, "offscreen must emit no hits (including overscan, raw and unconditional)");
    assert_eq!(tree.clips.nodes().len(), clips_before, "offscreen must not leak clips");
    assert_eq!(tree.effects.len(), effects_before, "offscreen must not leak effects");
    assert_eq!(tree.transforms.len(), transforms_before, "offscreen must not leak transforms");
    assert_eq!(tree.overlays.len(), overlays_before, "offscreen must not leak overlays");
    assert_eq!(tree.list.layers.len(), layers_before, "offscreen must not leak retained layers");
    assert!(!tree.elevated, "offscreen must not alter elevated");
    assert_eq!(tree.base_rect, Rect::ZERO, "offscreen must not alter base_rect");

    let after_val = transitions.borrow_mut().resolve_value_for(&1, anim_key, None, 100.0, Some(tr), 250_000_000);
    assert!((after_val - 84.375).abs() < 1.0, "offscreen must not disturb active transition: {after_val}");

    let retained = tree.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut focus_nodes = Vec::new();
    retained.emit_focus_entries_with(|entry, _| focus_nodes.push((entry.node, entry.scroll_reveal)));
    assert_eq!(focus_nodes.len(), 3);
    assert_eq!(focus_nodes[0].0, vis_node);
    assert_eq!(focus_nodes[1].0, near_node);
    assert_eq!(focus_nodes[2].0, far_node);
    assert!(focus_nodes[1].1.is_some() && focus_nodes[2].1.is_some());

    let mut a11y_builder = crate::a11y::TreeBuilder::new(NodeId(1), NodeId(1));
    let mut bounds = std::collections::HashMap::new();
    retained.emit_declared_a11y([0.0, 0.0], |_| None, &[], &mut a11y_builder, &mut bounds);
    let a11y_tree = a11y_builder.finish(Node::new(Role::Window));
    let a11y_ids: Vec<NodeId> = a11y_tree.update.nodes.into_iter().map(|(id, _)| id).collect();
    assert!(a11y_ids.contains(&vis_node));
    assert!(a11y_ids.contains(&near_node));
    assert!(a11y_ids.contains(&far_node));
}

#[test]
fn secondary_press_capture_tracks_until_up_or_cancel_without_setting_contact() {
    use crate::{ComponentInput, KeyModifiers, SceneAssembly, WindowShell};
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev {
        Down(MouseButton),
        Move(MouseButton),
        Up(MouseButton),
        Cancel(MouseButton),
        SecondaryClick,
    }

    struct SecComp;
    impl Component for SecComp {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = bool;
        type Target = u8;
        type Msg = Ev;
        fn key(&self) -> u8 { 1 }
        fn takes_secondary_press(ctx: &bool, target: &u8) -> bool { *ctx && *target == 1 }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            out.hit(Rect::new(0.0, 0.0, 100.0, 100.0), 1);
        }
        fn handle(&mut self, _: &mut bool, _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Ev> {
            match input {
                ComponentInput::Pointer(ev, _) => {
                    let PointerSource::Mouse { button } = ev.source else { return Update::ignored() };
                    match ev.phase {
                        PointerPhase::Down => Update::intent(Ev::Down(button)).with_capture(),
                        PointerPhase::Move => Update::intent(Ev::Move(button)),
                        PointerPhase::Up => Update::intent(Ev::Up(button)).with_release(),
                        PointerPhase::Cancel | PointerPhase::Leave => Update::intent(Ev::Cancel(button)).with_release(),
                    }
                }
                ComponentInput::SecondaryClick(_) => Update::intent(Ev::SecondaryClick),
                _ => Update::ignored(),
            }
        }
    }

    let vp = [100.0, 100.0];
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(SecComp);
    let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(1, 1, [1; 3], ctk_scene::CornerCurve::SQUIRCLE);

    let down = { let __ev = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Down, [50.0, 50.0], vp, 10); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| false) };
    assert!(down.intents_vec().is_empty() && !comps.has_capture());

    let down = { let __ev = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Down, [50.0, 50.0], vp, 20); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| true) };
    assert_eq!(down.intents_vec(), [Ev::Down(MouseButton::Secondary)]);
    assert!(comps.has_capture());
    assert_eq!(comps.captured_owner(), Some(1));
    assert_eq!(comps.captured_primary_owner(), None);
    assert!(comps.takes_secondary_click(&false, PointerSource::Mouse { button: MouseButton::Secondary }, &1));
    assert_eq!(comps.contact(), None);

    let dup_sec = { let __ev = crate::SecondaryClickEvent { source: PointerSource::Mouse { button: MouseButton::Secondary }, pos: [50.0, 50.0], modifiers: KeyModifiers::default(), now_ns: 21 }; let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_secondary_click(&mut comps, __press, &mut shell, __ev, |_| false, |_, _| true) };
    assert!(dup_sec.consumed && dup_sec.intents_vec().is_empty());

    let mv = { let __ev = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Move, [60.0, 60.0], vp, 30); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| false) };
    assert_eq!(mv.intents_vec(), [Ev::Move(MouseButton::Secondary)]);

    let up = { let __ev = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Up, [60.0, 60.0], vp, 40); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| false) };
    assert_eq!(up.intents_vec(), [Ev::Up(MouseButton::Secondary)]);
    assert!(!comps.has_capture());
    assert!(!comps.takes_secondary_click(&false, PointerSource::Mouse { button: MouseButton::Secondary }, &1));
    assert!(comps.takes_secondary_click(&true, PointerSource::Mouse { button: MouseButton::Secondary }, &1));

    let _ = { let __ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [50.0, 50.0], vp, 50); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| true) };
    assert_eq!(comps.captured_primary_owner(), Some(1));
    let sec_during_primary = { let __ev = PointerEvent::mouse(MouseButton::Secondary, PointerPhase::Down, [50.0, 50.0], vp, 60); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| true) };
    assert!(sec_during_primary.intents_vec().is_empty());
    let primary_up = { let __ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [50.0, 50.0], vp, 70); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| true) };
    assert_eq!(primary_up.intents_vec(), [Ev::Up(MouseButton::Primary)]);
}

#[test]
fn hold_pickup_lifts_drag_without_delivering_long_press() {
    use crate::{ComponentInput, GestureOffers, LeafOffers, SceneAssembly, TooltipCatalog, WindowShell};
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev { LongPress, Lifted, Moved, Up }

    struct PickupComp;
    impl Component for PickupComp {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = u8;
        type Msg = Ev;
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            (GestureOffers::TAP | GestureOffers::HOLD_PICKUP).into()
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            out.hit(Rect::new(0.0, 0.0, 120.0, 120.0), 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<Ev> {
            match input {
                ComponentInput::LongPress(_) => Update::intent(Ev::LongPress),
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down if crate::Pickup::Hold.lifts(ev) => Update::intent(Ev::Lifted).with_capture(),
                    PointerPhase::Move => Update::intent(Ev::Moved),
                    PointerPhase::Up => Update::intent(Ev::Up).with_release(),
                    _ => Update::ignored(),
                },
                _ => Update::ignored(),
            }
        }
    }

    let vp = [120.0, 120.0];
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(PickupComp);
    let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let mut shell: WindowShell<(), (), u8, u8> = WindowShell::new(1, 1, [1; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let tip = crate::DefaultTheme::dark().tooltip_style(crate::DefaultClass, crate::SurfaceTone::Opaque);

    let touch = |phase, pos, t| PointerEvent::touch(1, phase, pos, vp, t).with_device_ns(t);
    let _ = { let __ev = touch(PointerPhase::Down, [40.0, 40.0], 10_000_000); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    let tick = crate::dispatch_timers(&mut comps, &mut shell, 10_000_000 + crate::LONG_PRESS_NS + 10_000_000, &tip, |_| ());
    assert!(tick.general.intents_vec().is_empty() && tick.gestures.iter().all(|(_, o)| o.intents_vec().is_empty()), "pickup hold must not emit LongPress");

    let mv = { let __ev = touch(PointerPhase::Move, [64.0, 40.0], 10_000_000 + crate::LONG_PRESS_NS + 30_000_000); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(mv.intents_vec(), [Ev::Lifted, Ev::Moved]);

    let up = { let __ev = touch(PointerPhase::Up, [64.0, 40.0], 10_000_000 + crate::LONG_PRESS_NS + 50_000_000); let __press = assembly.hits.resolve_press(__ev.pos, &[], Some(__ev.source)); crate::dispatch_pointer_event(&mut comps, __press, &mut shell, __ev, |_, _| ()) };
    assert_eq!(up.intents_vec(), [Ev::Up]);
}

#[test]
fn scrollbar_thumb_drag_ignores_other_contacts_and_allows_same_contact_restart() {
    let vp = [300.0, 400.0];
    let track = crate::widget::ScrollbarTrack {
        viewport: Rect::new(0.0, 0.0, 300.0, 400.0),
        trough: Rect::new(290.0, 4.0, 6.0, 392.0),
        thumb_height: 98.0,
        max_offset: 1200.0,
        band_floor: 280.0,
    };
    let mut scroll = ScrollView::new(ScrollAreaKey(77));
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let touch = PointerSource::Touch { id: 1 };
    let pm = crate::PressId::alloc(mouse);
    let pt = crate::PressId::alloc(touch);
    let thumb = track.thumb(0.0);
    let start = [thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5];

    let down: Option<Update<()>> = scroll.handle_scrollbar_pointer(&PointerEvent::from_source(mouse, PointerPhase::Down, start, vp, 1).with_press_id(Some(pm)), Some(track));
    assert!(down.is_some_and(|u| u.consumed) && scroll.has_active_drag());
    let mv: Option<Update<()>> = scroll.handle_scrollbar_pointer(&PointerEvent::from_source(mouse, PointerPhase::Move, [start[0], start[1] + 50.0], vp, 2).with_press_id(Some(pm)), Some(track));
    assert!(mv.is_some_and(|u| u.consumed));
    let after_mouse = scroll.presented_offset_y();
    assert!(after_mouse > 100.0);

    for phase in [PointerPhase::Down, PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
        let foreign: Option<Update<()>> = scroll.handle_scrollbar_pointer(
            &PointerEvent::from_source(touch, phase, [start[0], start[1] + 250.0], vp, 3).with_press_id(Some(pt)).with_held(pm),
            Some(track),
        );
        if phase == PointerPhase::Down {
            assert!(foreign.is_some_and(|u| u.consumed && u.capture == CaptureAction::None && u.ops.is_empty()), "touch Down on held scrollbar must refuse without capturing");
        } else {
            assert!(foreign.is_none(), "touch {phase:?} must be ignored during mouse scrollbar drag");
        }
        assert!(scroll.has_active_drag(), "touch {phase:?} must keep mouse scrollbar drag active");
        assert_eq!(scroll.presented_offset_y(), after_mouse, "touch {phase:?} must not scroll");
    }

    let pm2 = crate::PressId::alloc(mouse);
    let restart: Option<Update<()>> = scroll.handle_scrollbar_pointer(&PointerEvent::from_source(mouse, PointerPhase::Down, [start[0], start[1] + 50.0], vp, 4).with_press_id(Some(pm2)), Some(track));
    assert!(restart.is_some_and(|u| u.consumed) && scroll.has_active_drag());
    let mv2: Option<Update<()>> = scroll.handle_scrollbar_pointer(&PointerEvent::from_source(mouse, PointerPhase::Move, [start[0], start[1] + 90.0], vp, 5).with_press_id(Some(pm2)), Some(track));
    assert!(mv2.is_some_and(|u| u.consumed) && scroll.presented_offset_y() > after_mouse);
    let up: Option<Update<()>> = scroll.handle_scrollbar_pointer(&PointerEvent::from_source(mouse, PointerPhase::Up, [start[0], start[1] + 90.0], vp, 6).with_press_id(Some(pm2)), Some(track));
    assert!(up.is_some_and(|u| u.consumed) && !scroll.has_active_drag());
}

#[test]
fn slider_group_drag_ignores_other_contacts_and_allows_same_contact_restart() {
    let vp = [300.0, 100.0];
    let track = Rect::new(20.0, 20.0, 200.0, 24.0);
    let mut group: SliderGroup<u32, ()> = SliderGroup::with_filter(|_| true);
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let touch = PointerSource::Touch { id: 1 };
    let pm = crate::PressId::alloc(mouse);
    let pt = crate::PressId::alloc(touch);
    let hit = |val| Some(SliderHit { id: &1u32, track, vertical: false, value: val, meta: &() });

    let down = group.handle_pointer(
        &PointerEvent::from_source(mouse, PointerPhase::Down, [70.0, 32.0], vp, 1).with_press_id(Some(pm)),
        hit(0.0),
        || 1,
        |_, _, f| f,
        |id, phase, v, _| Some((*id, phase, v)),
    );
    assert!(down.is_some_and(|u| u.consumed) && group.is_dragging());
    let after_mouse = group.optimistic_value(&1).unwrap();
    assert!((after_mouse - 0.25).abs() < 1e-3);

    for phase in [PointerPhase::Down, PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
        let foreign = group.handle_pointer(
            &PointerEvent::from_source(touch, phase, [200.0, 32.0], vp, 2).with_press_id(Some(pt)).with_held(pm),
            hit(after_mouse),
            || 2,
            |_, _, f| f,
            |id, phase, v, _| Some((*id, phase, v)),
        );
        if phase == PointerPhase::Down {
            assert!(foreign.is_some_and(|u| u.consumed && u.capture == CaptureAction::None && u.ops.is_empty()), "touch Down on held slider must refuse without capturing");
        } else {
            assert!(foreign.is_none(), "touch {phase:?} must be ignored while mouse drags slider");
        }
        assert!(group.is_dragging(), "touch {phase:?} must not end mouse slider drag");
        assert_eq!(group.optimistic_value(&1), Some(after_mouse), "touch {phase:?} must not alter value");
    }

    let pm2 = crate::PressId::alloc(mouse);
    let restart = group.handle_pointer(
        &PointerEvent::from_source(mouse, PointerPhase::Down, [120.0, 32.0], vp, 3).with_press_id(Some(pm2)),
        hit(after_mouse),
        || 3,
        |_, _, f| f,
        |id, phase, v, _| Some((*id, phase, v)),
    );
    assert!(restart.is_some_and(|u| u.consumed) && group.is_dragging());
    assert!((group.optimistic_value(&1).unwrap() - 0.5).abs() < 1e-3);
    let up = group.handle_pointer(
        &PointerEvent::from_source(mouse, PointerPhase::Up, [170.0, 32.0], vp, 4).with_press_id(Some(pm2)),
        None,
        || 4,
        |_, _, f| f,
        |id, phase, v, _| Some((*id, phase, v)),
    );
    assert!(up.is_some_and(|u| u.consumed) && !group.is_dragging());
    assert!((group.optimistic_value(&1).unwrap() - 0.75).abs() < 1e-3);

    let p1 = crate::PressId::alloc(PointerSource::Touch { id: 10 });
    let p2 = crate::PressId::alloc(PointerSource::Touch { id: 11 });
    let hit_id = |id: &'static u32, val| Some(SliderHit { id, track, vertical: false, value: val, meta: &() });
    let d1 = group.handle_pointer(
        &PointerEvent::from_source(p1.source, PointerPhase::Down, [70.0, 32.0], vp, 5).with_press_id(Some(p1)),
        hit_id(&1, 0.0), || 5, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)),
    ).unwrap();
    assert!(d1.requests_capture());
    let d2 = group.handle_pointer(
        &PointerEvent::from_source(p2.source, PointerPhase::Down, [170.0, 32.0], vp, 6).with_press_id(Some(p2)).with_held(p1),
        hit_id(&2, 0.0), || 6, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)),
    ).unwrap();
    assert!(d2.requests_capture());
    let m1 = group.handle_pointer(
        &PointerEvent::from_source(p1.source, PointerPhase::Move, [120.0, 32.0], vp, 7).with_press_id(Some(p1)).with_held(p2),
        None, || 7, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)),
    ).unwrap();
    let m2 = group.handle_pointer(
        &PointerEvent::from_source(p2.source, PointerPhase::Move, [200.0, 32.0], vp, 8).with_press_id(Some(p2)).with_held(p1),
        None, || 8, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)),
    ).unwrap();
    assert!(m1.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent((1, PointerPhase::Move, _, p)) if *p == p1)));
    assert!(m2.ops.iter().any(|op| matches!(op, crate::UpdateOp::Intent((2, PointerPhase::Move, _, p)) if *p == p2)));
    assert!((group.optimistic_value(&1).unwrap() - 0.5).abs() < 1e-3);
    assert!((group.optimistic_value(&2).unwrap() - 0.9).abs() < 1e-3);
    let _ = group.handle_pointer(&PointerEvent::from_source(p1.source, PointerPhase::Up, [120.0, 32.0], vp, 9).with_press_id(Some(p1)).with_held(p2), None, || 9, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)));
    assert!(group.is_dragging());
    let _ = group.handle_pointer(&PointerEvent::from_source(p2.source, PointerPhase::Up, [200.0, 32.0], vp, 10).with_press_id(Some(p2)), None, || 10, |_, _, f| f, |id, phase, v, p| Some((*id, phase, v, p)));
    assert!(!group.is_dragging());
}

#[test]
fn surface_scope_stamps_nested_scroll_overlay_and_restores_on_rewind() {
    use crate::hit::{PressHitKind, SurfaceShape, SurfaceSlot};
    use ctk_scene::{CornerCurve, SurfaceId};

    let s1 = SurfaceId::session(11);
    let bind = |slot: SurfaceSlot| match slot.0 {
        1 => Some(s1),
        2 => Some(SurfaceId::session(22)),
        _ => None,
    };
    let mut builder = crate::SubtreeBuilder::<u8, u8>::new(
        [400.0, 300.0], 1.0, false, crate::InteractionSnapshot::default(), CornerCurve::SQUIRCLE,
    );
    let pool = crate::StableTransformPool::<u8>::default();
    {
        let mut ctx = crate::PaintCtx::from_builder(&mut builder);
        ctx.hit_unconditional(Rect::new(0.0, 0.0, 20.0, 20.0), 1);
        ctx.surface_body(SurfaceSlot(1), SurfaceShape::Rect(Rect::new(20.0, 20.0, 200.0, 200.0)), 10, |ctx, _| {
            ctx.hit_unconditional(Rect::new(30.0, 30.0, 40.0, 30.0), 11);
            ctx.with_scroll(
                &pool,
                crate::ScrollSpec {
                    key: 1,
                    viewport: Rect::new(30.0, 70.0, 120.0, 60.0),
                    content_height: 200.0,
                    offset_y: 0.0,
                    axis: crate::GestureAxis::Vertical,
                },
                |_, _| 12,
                |ctx, _| {
                    ctx.hit(Rect::new(35.0, 75.0, 80.0, 25.0), 13);
                },
            );
            let ov = ctx.begin_overlay();
            ctx.hit_unconditional(Rect::new(240.0, 40.0, 50.0, 30.0), 14);
            ctx.end_overlay(ov);
            let mark = ctx.out.mark();
            ctx.in_surface(SurfaceSlot(2), |ctx| {
                ctx.hit_unconditional(Rect::new(140.0, 140.0, 30.0, 30.0), 15);
                ctx.out.rewind_paint(mark);
            });
            ctx.hit_unconditional(Rect::new(150.0, 150.0, 40.0, 40.0), 16);
        });
        ctx.hit_unconditional(Rect::new(300.0, 20.0, 40.0, 40.0), 2);
    }
    let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut assembly = crate::SceneAssembly::<u8, u8>::new(
        TransformTree::new(), [400.0, 300.0], 1.0, 0.0, CornerCurve::SQUIRCLE,
    );
    let offsets = subtree.splice_into_with_clips(
        [0.0, 0.0], false, true, &[], &mut assembly.splice_target(), |_| 1, bind,
    );
    subtree.splice_overlays(offsets, [0.0, 0.0], true, &[], &mut assembly.splice_target(), |_| 1, bind);
    let hits = assembly.hits;

    let outside = hits.resolve_press([10.0, 10.0], &[], None);
    assert_eq!(outside.kind(), PressHitKind::Control);
    assert_eq!(outside.surface(), None);

    let body = hits.resolve_press([25.0, 25.0], &[], None);
    assert_eq!(body.kind(), PressHitKind::Control);
    assert_eq!(body.hit().map(|(h, _)| h.target), Some(10));
    assert_eq!(body.surface(), Some(s1));

    let scrolled = hits.resolve_press([50.0, 85.0], &[], None);
    assert_eq!(scrolled.hit().map(|(h, _)| h.target), Some(13));
    assert_eq!(scrolled.surface(), Some(s1));

    let overlay = hits.resolve_press([260.0, 50.0], &[], None);
    assert_eq!(overlay.hit().map(|(h, _)| h.target), Some(14));
    assert_eq!(overlay.surface(), Some(s1));

    let after_rewind = hits.resolve_press([160.0, 160.0], &[], None);
    assert_eq!(after_rewind.hit().map(|(h, _)| h.target), Some(16));
    assert_eq!(after_rewind.surface(), Some(s1));

    let after_scope = hits.resolve_press([310.0, 30.0], &[], None);
    assert_eq!(after_scope.hit().map(|(h, _)| h.target), Some(2));
    assert_eq!(after_scope.surface(), None);
}

#[test]
fn retained_surface_slot_rebinds_id_on_reused_subtree_and_overlay_pass() {
    use crate::hit::{SurfaceShape, SurfaceSlot};
    use ctk_scene::{CornerCurve, SurfaceId};

    struct SlottedSurface {
        builds: usize,
    }
    impl crate::Component for SlottedSurface {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = SurfaceId;
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn bind_surface(&self, ctx: &Self::BuildCtx<'_>, slot: SurfaceSlot) -> Option<SurfaceId> {
            (slot == SurfaceSlot(7)).then_some(*ctx)
        }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, paint: &mut crate::PaintCtx<'_, u8, u8>) {
            self.builds += 1;
            paint.surface_body(
                SurfaceSlot(7),
                SurfaceShape::Rect(Rect::new(10.0, 10.0, 100.0, 100.0)),
                1,
                |paint, _| {
                    paint.hit_unconditional(Rect::new(20.0, 20.0, 30.0, 30.0), 2);
                    let ov = paint.begin_overlay();
                    paint.hit_unconditional(Rect::new(130.0, 20.0, 30.0, 30.0), 3);
                    paint.end_overlay(ov);
                },
            );
        }
        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect,
            _: crate::ComponentInput<'_, u8, u8>,
        ) -> crate::Update<()> {
            crate::Update::ignored()
        }
    }

    let mut comps = crate::Components::new(CornerCurve::SQUIRCLE);
    comps.push(SlottedSurface { builds: 0 });

    let first = SurfaceId::session(101);
    let mut a1 = crate::SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, CornerCurve::SQUIRCLE);
    comps.build_scene(&first, [200.0, 200.0], 1.0, &mut a1.splice_target());
    assert_eq!(a1.hits.resolve_press([25.0, 25.0], &[], None).surface(), Some(first));
    assert_eq!(a1.hits.resolve_press([140.0, 25.0], &[], None).surface(), Some(first));

    let second = SurfaceId::session(202);
    let mut a2 = crate::SceneAssembly::new(TransformTree::new(), [200.0, 200.0], 1.0, 0.0, CornerCurve::SQUIRCLE);
    comps.build_scene(&second, [200.0, 200.0], 1.0, &mut a2.splice_target());
    assert_eq!(a2.hits.resolve_press([25.0, 25.0], &[], None).surface(), Some(second));
    assert_eq!(a2.hits.resolve_press([140.0, 25.0], &[], None).surface(), Some(second));
    assert_eq!(comps.get(&1).unwrap().builds, 1);
}

#[test]
fn connector_beats_canvas_and_body_loses_to_controls_and_respects_path_mask_notch() {
    use crate::hit::{PressHitKind, SurfaceShape, SurfaceSlot};
    use ctk_scene::{CornerCurve, HitMask, PathMask, PathSegment, SurfaceId};
    use std::sync::Arc;

    let body_id = SurfaceId::session(1);
    let conn_id = SurfaceId::session(2);
    let bind = |slot: SurfaceSlot| match slot.0 {
        1 => Some(body_id),
        2 => Some(conn_id),
        _ => None,
    };
    let notched = Arc::new(PathMask {
        fill: vec![
            PathSegment::Move([0.0, 0.0]),
            PathSegment::Line([100.0, 0.0]),
            PathSegment::Line([100.0, 100.0]),
            PathSegment::Line([0.0, 100.0]),
            PathSegment::Close,
        ],
        subtract: vec![
            PathSegment::Move([60.0, 0.0]),
            PathSegment::Line([100.0, 0.0]),
            PathSegment::Line([100.0, 40.0]),
            PathSegment::Cubic([[80.0, 40.0], [60.0, 20.0], [60.0, 0.0]]),
            PathSegment::Close,
        ],
    });

    let mut builder = crate::SubtreeBuilder::<u8, u8>::new(
        [300.0, 300.0], 1.0, false, crate::InteractionSnapshot::default(), CornerCurve::SQUIRCLE,
    );
    {
        let mut ctx = crate::PaintCtx::from_builder(&mut builder);
        ctx.surface_body(SurfaceSlot(1), SurfaceShape::Rect(Rect::new(0.0, 0.0, 150.0, 150.0)), 10, |ctx, _| {
            ctx.hit_unconditional(Rect::new(10.0, 10.0, 40.0, 40.0), 11);
        });
        ctx.in_surface(SurfaceSlot(2), |ctx| {
            ctx.connector_hit(
                SurfaceShape::Masked {
                    rect: Rect::new(20.0, 20.0, 100.0, 100.0),
                    mask: HitMask::Path { origin: [0.0, 0.0], scale: 1.0, path: notched },
                },
                20,
            );
        });
    }
    let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut assembly = crate::SceneAssembly::<u8, u8>::new(
        TransformTree::new(), [300.0, 300.0], 1.0, 0.0, CornerCurve::SQUIRCLE,
    );
    let _ = subtree.splice_into_with_clips(
        [0.0, 0.0], false, true, &[], &mut assembly.splice_target(), |_| 1, bind,
    );
    let hits = assembly.hits;

    let over_control = hits.resolve_press([30.0, 30.0], &[], None);
    assert_eq!(over_control.kind(), PressHitKind::Control);
    assert_eq!(over_control.hit().map(|(h, _)| h.target), Some(11));
    assert_eq!(over_control.surface(), Some(body_id));

    let over_body_only = hits.resolve_press([70.0, 70.0], &[], None);
    assert_eq!(over_body_only.kind(), PressHitKind::Control);
    assert_eq!(over_body_only.hit().map(|(h, _)| h.target), Some(20));
    assert_eq!(over_body_only.surface(), Some(conn_id));

    let in_notch = hits.resolve_press([110.0, 30.0], &[], None);
    assert_eq!(in_notch.kind(), PressHitKind::Control);
    assert_eq!(in_notch.hit().map(|(h, _)| h.target), Some(10));
    assert_eq!(in_notch.surface(), Some(body_id));

    let over_canvas_notch = {
        let mut b2 = crate::SubtreeBuilder::<u8, u8>::new(
            [200.0, 200.0], 1.0, false, crate::InteractionSnapshot::default(), CornerCurve::SQUIRCLE,
        );
        {
            let mut ctx = crate::PaintCtx::from_builder(&mut b2);
            let notch_only = Arc::new(PathMask {
                fill: vec![
                    PathSegment::Move([0.0, 0.0]),
                    PathSegment::Line([100.0, 0.0]),
                    PathSegment::Line([100.0, 100.0]),
                    PathSegment::Line([0.0, 100.0]),
                    PathSegment::Close,
                ],
                subtract: vec![
                    PathSegment::Move([50.0, 0.0]),
                    PathSegment::Line([100.0, 0.0]),
                    PathSegment::Line([100.0, 50.0]),
                    PathSegment::Line([50.0, 50.0]),
                    PathSegment::Close,
                ],
            });
            ctx.in_surface(SurfaceSlot(2), |ctx| {
                ctx.connector_hit(
                    SurfaceShape::Masked {
                        rect: Rect::new(0.0, 0.0, 100.0, 100.0),
                        mask: HitMask::Path { origin: [0.0, 0.0], scale: 1.0, path: notch_only },
                    },
                    20,
                );
            });
        }
        let s2 = b2.finish(1, None, Rect::ZERO, false, |_| 1);
        let mut a2 = crate::SceneAssembly::<u8, u8>::new(
            TransformTree::new(), [200.0, 200.0], 1.0, 0.0, CornerCurve::SQUIRCLE,
        );
        let _ = s2.splice_into_with_clips(
            [0.0, 0.0], false, true, &[], &mut a2.splice_target(), |_| 1, bind,
        );
        (a2.hits.resolve_press([20.0, 20.0], &[], None).surface(), a2.hits.resolve_press([80.0, 20.0], &[], None).kind())
    };
    assert_eq!(over_canvas_notch, (Some(conn_id), PressHitKind::Canvas));
}

#[test]
fn resolve_press_and_secondary_click_handle_blocker_canvas_and_mouse_only_scrollbar() {
    use crate::hit::{PressHitKind, SurfaceSlot};
    use ctk_scene::{CornerCurve, HitPointerKind, SurfaceId};

    struct BarComp {
        secondary: Vec<u8>,
    }
    impl crate::Component for BarComp {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn bind_surface(&self, _: &(), slot: SurfaceSlot) -> Option<SurfaceId> {
            (slot == SurfaceSlot(5)).then_some(SurfaceId::session(5))
        }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, paint: &mut crate::PaintCtx<'_, u8, u8>) {
            paint.in_surface(SurfaceSlot(5), |paint| {
                paint.hit_unconditional(Rect::new(10.0, 10.0, 100.0, 40.0), 1);
                let track = crate::widget::ScrollbarTrack {
                    viewport: Rect::new(10.0, 10.0, 100.0, 40.0),
                    trough: Rect::new(90.0, 10.0, 10.0, 40.0),
                    thumb_height: 20.0,
                    max_offset: 100.0,
                    band_floor: 80.0,
                };
                paint.scrollbar_hit(track, 2);
            });
            paint.block_content(Rect::new(10.0, 70.0, 100.0, 40.0), 3);
        }
        fn handle(
            &mut self, _: &mut (), hit: Option<&crate::RoutedHit<u8, u8>>, _: Rect,
            input: crate::ComponentInput<'_, u8, u8>,
        ) -> crate::Update<u8> {
            if matches!(input, crate::ComponentInput::SecondaryClick(_))
                && let Some(h) = hit
            {
                self.secondary.push(h.target);
                return crate::Update::intent(h.target);
            }
            crate::Update::ignored()
        }
    }

    let mut comps = crate::Components::new(CornerCurve::SQUIRCLE);
    comps.push(BarComp { secondary: Vec::new() });
    let mut assembly = crate::SceneAssembly::new(
        TransformTree::new(), [200.0, 200.0], 1.0, 0.0, CornerCurve::SQUIRCLE,
    );
    comps.build_scene(&(), [200.0, 200.0], 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let router_regions = hits.to_hit_test_regions();

    let mouse = Some(crate::PointerSource::Mouse { button: crate::MouseButton::Primary });
    let pen = Some(crate::PointerSource::Pen { tool_id: 1 });
    let touch = Some(crate::PointerSource::Touch { id: 1 });

    let over_sb_mouse = hits.resolve_press([95.0, 25.0], &[], mouse);
    assert_eq!(over_sb_mouse.kind(), PressHitKind::Control);
    assert_eq!(over_sb_mouse.hit().map(|(h, _)| h.target), Some(2));
    assert_eq!(over_sb_mouse.surface(), Some(SurfaceId::session(5)));

    let over_sb_pen = hits.resolve_press([95.0, 25.0], &[], pen);
    assert_eq!(over_sb_pen.kind(), PressHitKind::Control);
    assert_eq!(over_sb_pen.hit().map(|(h, _)| h.target), Some(1));
    assert_eq!(over_sb_pen.surface(), Some(SurfaceId::session(5)));

    let over_sb_touch = hits.resolve_press([95.0, 25.0], &[], touch);
    assert_eq!(over_sb_touch.hit().map(|(h, _)| h.target), Some(1));

    let blocker = hits.resolve_press([50.0, 90.0], &[], mouse);
    assert_eq!(blocker.kind(), PressHitKind::Blocker);
    assert!(blocker.hit().is_none());

    let canvas = hits.resolve_press([180.0, 180.0], &[], mouse);
    assert_eq!(canvas.kind(), PressHitKind::Canvas);
    assert!(canvas.hit().is_none());
    assert_eq!(canvas.surface(), None);

    let mut sb_only = crate::SubtreeBuilder::<u8, u8>::new(
        [100.0, 100.0], 1.0, false, crate::InteractionSnapshot::default(), CornerCurve::SQUIRCLE,
    );
    {
        let mut ctx = crate::PaintCtx::from_builder(&mut sb_only);
        let track = crate::widget::ScrollbarTrack {
            viewport: Rect::new(0.0, 10.0, 30.0, 80.0),
            trough: Rect::new(15.0, 10.0, 10.0, 80.0),
            thumb_height: 20.0,
            max_offset: 100.0,
            band_floor: 10.0,
        };
        ctx.scrollbar_hit(track, 9);
    }
    let sb_sub = sb_only.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut sb_asm = crate::SceneAssembly::<u8, u8>::new(
        TransformTree::new(), [100.0, 100.0], 1.0, 0.0, CornerCurve::SQUIRCLE,
    );
    let _ = sb_sub.splice_into_with_clips(
        [0.0, 0.0], false, true, &[], &mut sb_asm.splice_target(), |_| 1, |_| None,
    );
    let sb_regions = sb_asm.hits.to_hit_test_regions();
    assert!(sb_regions.opaque_hit_sampled_for([18.0, 20.0], HitPointerKind::Mouse, &[], &[]).is_some());
    assert!(sb_regions.opaque_hit_sampled_for([18.0, 20.0], HitPointerKind::Pen, &[], &[]).is_none());
    assert!(sb_regions.opaque_hit_sampled_for([18.0, 20.0], HitPointerKind::Touch, &[], &[]).is_none());
    assert!(router_regions.opaque_hit_sampled_for([95.0, 25.0], HitPointerKind::Pen, &[], &[]).is_some());

    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], CornerCurve::SQUIRCLE);
    let sec_pen = crate::SecondaryClickEvent {
        pos: [95.0, 25.0],
        source: crate::PointerSource::Pen { tool_id: 2 },
        now_ns: 1,
        modifiers: crate::KeyModifiers::default(),
    };
    let out_pen = crate::dispatch_secondary_click(
        &mut comps, hits.resolve_press(sec_pen.pos, &[], Some(sec_pen.source)), &mut shell, sec_pen, |_| false, |_, _| (),
    );
    assert_eq!(out_pen.intents_vec(), vec![1]);

    let sec_blocker = crate::SecondaryClickEvent {
        pos: [50.0, 90.0],
        source: crate::PointerSource::Mouse { button: crate::MouseButton::Secondary },
        now_ns: 2,
        modifiers: crate::KeyModifiers::default(),
    };
    let out_blocker = crate::dispatch_secondary_click(
        &mut comps, hits.resolve_press(sec_blocker.pos, &[], Some(sec_blocker.source)), &mut shell, sec_blocker, |_| false, |_, _| (),
    );
    assert!(out_blocker.intents_vec().is_empty());
}

#[test]
fn click_dismiss_surface_propagates_on_tap_and_drops_on_drag_or_cancel() {
    use ctk_scene::{CornerCurve, SteerKey, SteerKeys, SurfaceEntry, SurfaceId, SurfacePreset};

    const DROP_KEY: SteerKey = SteerKey::hashed(7, b"drag-target");

    struct TwoTargets;
    impl crate::Component for TwoTargets {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), target: &u8, _: &crate::PointerEvent, _: Rect) -> crate::LeafOffers {
            match *target {
                1 => crate::LeafOffers::NONE.drag_keeps(DROP_KEY),
                _ => crate::LeafOffers::gestures(
                    crate::GestureOffers::TAP | crate::GestureOffers::drag(crate::DragClaim::Horizontal),
                )
                .with_tap(crate::TapBinding::CONTROL)
                .drag_keeps(DROP_KEY),
            }
        }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, paint: &mut crate::PaintCtx<'_, u8, u8>) {
            paint.hit_unconditional(Rect::new(0.0, 0.0, 100.0, 40.0), 1);
            paint.hit_unconditional(Rect::new(0.0, 60.0, 100.0, 40.0), 2);
        }
        fn handle(
            &mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect,
            input: crate::ComponentInput<'_, u8, u8>,
        ) -> crate::Update<u8> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return crate::Update::ignored() };
            match ev.phase {
                crate::PointerPhase::Down => crate::Update::consumed().with_capture(),
                crate::PointerPhase::Move => crate::Update::consumed(),
                crate::PointerPhase::Up | crate::PointerPhase::Cancel | crate::PointerPhase::Leave => {
                    crate::Update::consumed().with_release()
                }
            }
        }
    }

    let vp = [200.0, 200.0];
    let qm_id = SurfaceId::session(77);
    let surfaces = [SurfaceEntry {
        id: qm_id,
        parent: None,
        preset: SurfacePreset::PenAtPress,
        steered_by: SteerKeys::one(DROP_KEY),
    }];
    let mut comps = crate::Components::new(CornerCurve::SQUIRCLE);
    comps.push(TwoTargets);
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
    let hits = assembly.hits;
    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], CornerCurve::SQUIRCLE);
    let mouse = crate::PointerSource::Mouse { button: crate::MouseButton::Primary };
    let touch = crate::PointerSource::Touch { id: 1 };

    let down1 = crate::PointerEvent::from_source(mouse, crate::PointerPhase::Down, [40.0, 20.0], vp, 10);
    let o_down1 = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(down1.pos, &[], Some(down1.source)).with_surfaces(&surfaces, true),
        &mut shell, down1, |_, _| (),
    );
    assert!(o_down1.surfaces_dismissed.is_empty());
    let up1 = crate::PointerEvent::from_source(mouse, crate::PointerPhase::Up, [40.0, 20.0], vp, 20);
    let o_up1 = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(up1.pos, &[], Some(up1.source)).with_surfaces(&surfaces, true),
        &mut shell, up1, |_, _| (),
    );
    assert_eq!(o_up1.surfaces_dismissed, vec![qm_id]);

    let down2 = crate::PointerEvent::from_source(touch, crate::PointerPhase::Down, [40.0, 80.0], vp, 100);
    let _ = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(down2.pos, &[], Some(down2.source)).with_surfaces(&surfaces, true),
        &mut shell, down2, |_, _| (),
    );
    let up2 = crate::PointerEvent::from_source(touch, crate::PointerPhase::Up, [40.0, 80.0], vp, 120);
    let o_up2 = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(up2.pos, &[], Some(up2.source)).with_surfaces(&surfaces, true),
        &mut shell, up2, |_, _| (),
    );
    assert_eq!(o_up2.surfaces_dismissed, vec![qm_id]);

    let down3 = crate::PointerEvent::from_source(touch, crate::PointerPhase::Down, [40.0, 80.0], vp, 200);
    let _ = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(down3.pos, &[], Some(down3.source)).with_surfaces(&surfaces, true),
        &mut shell, down3, |_, _| (),
    );
    let mv3 = crate::PointerEvent::from_source(touch, crate::PointerPhase::Move, [95.0, 80.0], vp, 220);
    let _ = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(mv3.pos, &[], Some(mv3.source)).with_surfaces(&surfaces, true),
        &mut shell, mv3, |_, _| (),
    );
    let up3 = crate::PointerEvent::from_source(touch, crate::PointerPhase::Up, [95.0, 80.0], vp, 240);
    let o_up3 = crate::dispatch_pointer_event(
        &mut comps, hits.resolve_press(up3.pos, &[], Some(up3.source)).with_surfaces(&surfaces, true),
        &mut shell, up3, |_, _| (),
    );
    assert!(o_up3.surfaces_dismissed.is_empty());
}

#[test]
fn ctk_invented_surface_steering_popup_shielding_and_opener_rebind() {
    use ctk_scene::{CornerCurve, SteerKey, SteerKeys, SteerTarget, SurfaceEntry, SurfaceId, SurfacePreset};

    const OPENER_KEY: SteerKey = SteerKey::hashed(9, b"invented-opener");
    const POPUP_KEY: SteerKey = SteerKey::hashed(9, b"invented-popup-opener");
    const SLOT_DRAWER: crate::SurfaceSlot = crate::SurfaceSlot(1);

    struct InventedRig {
        drawer_id: SurfaceId,
        popup_open: bool,
        popup_id: SurfaceId,
        opens_popup_on_press: bool,
    }

    impl crate::Component for InventedRig {
        type Key = u8;
        type Target = u8;
        type Msg = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = bool;
        fn key(&self) -> u8 { 1 }
        fn can_reuse(&self) -> bool { false }
        fn bind_surface(&self, _: &(), slot: crate::SurfaceSlot) -> Option<SurfaceId> {
            (slot == SLOT_DRAWER).then_some(self.drawer_id)
        }
        fn opened_popup(ctx: &bool, _ops: &[crate::UpdateOp<u8>]) -> bool { *ctx }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, paint: &mut crate::PaintCtx<'_, u8, u8>) {
            paint.with_steer(Some(SteerTarget::yield_to_popup(OPENER_KEY)), |ctx| {
                ctx.hit_unconditional(Rect::new(0.0, 0.0, 40.0, 40.0), 1);
            });
            paint.hit_unconditional(Rect::new(50.0, 0.0, 40.0, 40.0), 2);
            paint.in_surface(SLOT_DRAWER, |ctx| {
                ctx.hit_unconditional(Rect::new(0.0, 60.0, 120.0, 80.0), 3);
            });
            paint.with_steer(Some(SteerTarget::keep(POPUP_KEY)), |ctx| {
                ctx.hit_unconditional(Rect::new(100.0, 0.0, 40.0, 40.0), 4);
            });
            if self.popup_open {
                let entry = SurfaceEntry {
                    id: self.popup_id,
                    parent: Some(self.drawer_id),
                    preset: SurfacePreset::POPUP_PASS_THROUGH,
                    steered_by: SteerKeys::one(POPUP_KEY),
                };
                paint.in_popup(entry, |ctx| {
                    ctx.hit_unconditional(Rect::new(140.0, 60.0, 80.0, 60.0), 5);
                });
            }
        }
        fn handle(
            &mut self, ctx: &mut bool, hit: Option<&crate::RoutedHit<u8, u8>>, _: Rect,
            input: crate::ComponentInput<'_, u8, u8>,
        ) -> crate::Update<u8> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return crate::Update::ignored() };
            let target = hit.map_or(0, |h| h.target);
            if ev.phase == crate::PointerPhase::Down && target == 1 && self.opens_popup_on_press {
                *ctx = true;
            }
            crate::Update::intent(target)
        }
    }

    let vp = [300.0, 200.0];
    let drawer_a = SurfaceId::session(10);
    let drawer_b = SurfaceId::session(11);
    let popup_id = SurfaceId::popover(20);
    let mut comps = crate::Components::new(CornerCurve::SQUIRCLE);
    comps.push(InventedRig { drawer_id: drawer_a, popup_open: false, popup_id, opens_popup_on_press: false });
    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], CornerCurve::SQUIRCLE);
    let mouse = crate::PointerSource::Mouse { button: crate::MouseButton::Primary };

    let build = |comps: &mut crate::Components<InventedRig>, drawer: SurfaceId| {
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let mut entries = vec![SurfaceEntry {
            id: drawer,
            parent: None,
            preset: SurfacePreset::BlocksMouseAndFinger,
            steered_by: SteerKeys::one(OPENER_KEY),
        }];
        entries.extend_from_slice(comps.scene_popups());
        let regions = assembly.hits.to_hit_test_regions().with_surfaces(entries.clone().into(), 8.0);
        (assembly.hits, entries, regions)
    };

    let (hits, entries, regions) = build(&mut comps, drawer_a);
    assert_eq!(regions.opaque_hit_sampled_for([20.0, 20.0], ctk_scene::HitPointerKind::Mouse, &[], &[]).unwrap().steer, Some(OPENER_KEY));
    assert_eq!(regions.opaque_hit_sampled_for([20.0, 80.0], ctk_scene::HitPointerKind::Mouse, &[], &[]).unwrap().surface, Some(drawer_a));

    let mut run = |comps: &mut crate::Components<InventedRig>, hits: &crate::OwnedHits<u8, u8>, entries: &[SurfaceEntry], pos: [f32; 2], t: u64| {
        let ev = crate::PointerEvent::from_source(mouse, crate::PointerPhase::Down, pos, vp, t);
        crate::dispatch_pointer_event(
            comps,
            hits.resolve_press(pos, &[], Some(mouse)).with_surfaces(entries, true),
            &mut shell,
            ev,
            |_, _| false,
        )
    };
    assert!(run(&mut comps, &hits, &entries, [20.0, 20.0], 1).surfaces_dismissed.is_empty(), "steering opener keeps drawer");
    assert!(run(&mut comps, &hits, &entries, [20.0, 80.0], 2).surfaces_dismissed.is_empty(), "inside drawer keeps drawer");
    assert_eq!(run(&mut comps, &hits, &entries, [70.0, 20.0], 3).surfaces_dismissed, vec![drawer_a], "outside control closes drawer");

    let entries_b = vec![SurfaceEntry {
        id: drawer_b,
        parent: None,
        preset: SurfacePreset::BlocksMouseAndFinger,
        steered_by: SteerKeys::one(OPENER_KEY),
    }];
    assert!(run(&mut comps, &hits, &entries_b, [20.0, 20.0], 4).surfaces_dismissed.is_empty(), "same opener key steers replacement drawer without rebuilding opener");

    comps.get_mut(&1).unwrap().popup_open = true;
    let (hits_p, entries_p, regions_p) = build(&mut comps, drawer_a);
    assert_eq!(comps.scene_popups().len(), 1);
    assert_eq!(hits_p.resolve_press([160.0, 80.0], &[], Some(mouse)).surface(), Some(popup_id));
    let route_popup = |pos: [f32; 2]| {
        let top = regions_p.opaque_hit_for(pos, ctk_scene::HitPointerKind::Mouse).unwrap();
        regions_p.decide_popups(
            ctk_scene::SurfacePress::control(
                top.surface,
                top.steer.map(SteerTarget::keep),
                ctk_scene::HitPointerKind::Mouse,
                true,
            )
            .with_menu_trigger(top.menu_trigger),
            &[],
        )
    };
    let in_popup = route_popup([160.0, 80.0]);
    assert!(in_popup.down.is_empty() && in_popup.state.shielded);
    let on_opener = route_popup([120.0, 20.0]);
    assert!(on_opener.down.is_empty() && on_opener.state.shielded);
    let outside_popup = route_popup([70.0, 20.0]);
    assert_eq!(outside_popup.down.as_ref(), &[popup_id], "router closes popup on outside press");
    assert!(outside_popup.state.shielded, "router carries shielding to dispatch");
    let ev_shielded = crate::PointerEvent::from_source(mouse, crate::PointerPhase::Down, [70.0, 20.0], vp, 7);
    let dispatched = crate::dispatch_pointer_event(
        &mut comps,
        hits_p.resolve_press([70.0, 20.0], &[], Some(mouse))
            .with_surfaces(&entries_p, true)
            .with_popup_state(outside_popup.state),
        &mut shell,
        ev_shielded,
        |_, _| false,
    );
    assert!(dispatched.surfaces_dismissed.is_empty(), "dispatch uses carried shielding and leaves drawer open");

    comps.get_mut(&1).unwrap().popup_open = false;
    comps.get_mut(&1).unwrap().opens_popup_on_press = true;
    let (hits_n, entries_n, _) = build(&mut comps, drawer_a);
    struct OpenedState {
        shell: crate::WindowShell<(), (), u8, u8>,
        opened: bool,
    }
    impl AsMut<crate::WindowShell<(), (), u8, u8>> for OpenedState {
        fn as_mut(&mut self) -> &mut crate::WindowShell<(), (), u8, u8> { &mut self.shell }
    }
    let mut opened_state = OpenedState {
        shell: crate::WindowShell::new(0, 0, [0; 3], CornerCurve::SQUIRCLE),
        opened: false,
    };
    let ev = crate::PointerEvent::from_source(mouse, crate::PointerPhase::Down, [20.0, 20.0], vp, 8);
    let out_open = crate::dispatch_pointer_event(
        &mut comps,
        hits_n.resolve_press([20.0, 20.0], &[], Some(mouse)).with_surfaces(&entries_n, true),
        &mut opened_state,
        ev,
        |s, _| {
            s.opened = true;
            s.opened
        },
    );
    assert_eq!(out_open.surfaces_dismissed, vec![drawer_a], "opening a new popup outside drawer overrides steering");
}

#[test]
fn overlay_escapes_inherited_clip_for_hits_and_a11y_while_keeping_transform_and_inner_clip() {
    use accesskit::{Node, NodeId, Role};
    use ctk_scene::{CornerCurve, Radii, Rect, ScrollTree, TransformId};
    use crate::retained::{SubtreeBuilder, SubtreeSpliceTarget};
    use crate::{LocalHit, MountGeneration, MountId, PaintCtx, TreeBuilder, WidgetId};

    let mount = MountId::new(WidgetId::next(), MountGeneration::INITIAL);
    let tx_id = TransformId::press_slot(0);
    let live_key = 0x5555u64;
    let outer_clip = Rect::new(0.0, 0.0, 100.0, 100.0);
    let live_rect_a = Rect::new(0.0, 0.0, 100.0, 100.0);
    let live_rect_b = Rect::new(0.0, 0.0, 60.0, 100.0);
    let inner_clip = Rect::new(120.0, 20.0, 40.0, 40.0);

    let before_hit = LocalHit::probe(mount, 1);
    let overlay_overhang = LocalHit::probe(mount, 2);
    let overlay_inner_ok = LocalHit::probe(mount, 3);
    let overlay_inner_cut = LocalHit::probe(mount, 4);
    let after_hit = LocalHit::probe(mount, 5);

    let (n_before, n_overhang, n_inner_ok, n_inner_cut, n_after) =
        (NodeId(10), NodeId(11), NodeId(12), NodeId(13), NodeId(14));

    let mut builder: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(
        [400.0, 300.0], 1.0, true, crate::InteractionSnapshot::empty(), CornerCurve::SQUIRCLE,
    );
    builder.transforms.push(crate::retained::SubtreeTransform {
        id: tx_id, parent: Some(TransformId::ROOT), translation: [10.0, 5.0], scale: [1.0, 1.0],
    });
    {
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let (h_start, a_start) = (ctx.out.hits.len(), ctx.out.a11y_len());
        ctx.with_transform(tx_id, |ctx| {
            ctx.with_live_clip(live_key, live_rect_a, Radii::ZERO, |ctx| {
                ctx.hit_unconditional(Rect::new(20.0, 20.0, 30.0, 20.0), before_hit);
                ctx.a11y(Some(NodeId(1)), n_before, || {
                    let mut n = Node::new(Role::Button);
                    n.set_bounds(accesskit::Rect::new(20.0, 20.0, 50.0, 40.0));
                    n
                });
                let ov = ctx.begin_overlay();
                ctx.hit_unconditional(Rect::new(140.0, 70.0, 40.0, 20.0), overlay_overhang);
                ctx.a11y(Some(NodeId(1)), n_overhang, || {
                    let mut n = Node::new(Role::Button);
                    n.set_bounds(accesskit::Rect::new(140.0, 70.0, 180.0, 90.0));
                    n
                });
                ctx.with_clip(inner_clip, Radii::ZERO, |ctx| {
                    ctx.hit_unconditional(Rect::new(125.0, 25.0, 20.0, 20.0), overlay_inner_ok);
                    ctx.a11y(Some(NodeId(1)), n_inner_ok, || {
                        let mut n = Node::new(Role::Button);
                        n.set_bounds(accesskit::Rect::new(125.0, 25.0, 145.0, 45.0));
                        n
                    });
                    ctx.hit_unconditional(Rect::new(170.0, 25.0, 20.0, 20.0), overlay_inner_cut);
                    ctx.a11y(Some(NodeId(1)), n_inner_cut, || {
                        let mut n = Node::new(Role::Button);
                        n.set_bounds(accesskit::Rect::new(170.0, 25.0, 190.0, 45.0));
                        n
                    });
                });
                ctx.end_overlay(ov);
                ctx.hit_unconditional(Rect::new(70.0, 20.0, 20.0, 20.0), after_hit);
                ctx.a11y(Some(NodeId(1)), n_after, || {
                    let mut n = Node::new(Role::Button);
                    n.set_bounds(accesskit::Rect::new(70.0, 20.0, 90.0, 40.0));
                    n
                });
            });
        });
        ctx.out.record_transform_bands(h_start..ctx.out.hits.len(), a_start..ctx.out.a11y_len(), tx_id, ctk_scene::ClipShape::rect(outer_clip));
    }

    let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
    let splice = |live_rect: Rect| {
        let mut list = ctk_scene::DisplayList::new(ctk_scene::Size::new(400.0, 300.0), 1.0);
        let mut clips = ctk_scene::ClipTree::new();
        let mut effects = ctk_scene::EffectTree::new();
        let mut scrolls = ScrollTree::new();
        let mut transforms = ctk_scene::TransformTree::new();
        let mut hits = crate::OwnedHits::new(CornerCurve::SQUIRCLE);
        let mut hit_transforms = Vec::new();
        let mut damage = Vec::new();
        let mut declared_scales = Vec::new();
        let mut declared_translations = Vec::new();
        let mut declared_settle_translations = Vec::new();
        let mut declared_opacities = Vec::new();
        let live_clips = [(live_key, live_rect, Radii::ZERO, [0.0, 0.0])];
        let mut target = SubtreeSpliceTarget {
            list: &mut list, clips: &mut clips, effects: &mut effects, damage: &mut damage, scrolls: &mut scrolls,
            transforms: &mut transforms, hits: &mut hits, hit_transforms: &mut hit_transforms,
            declared_scales: &mut declared_scales, declared_translations: &mut declared_translations,
            declared_settle_translations: &mut declared_settle_translations, declared_opacities: &mut declared_opacities,
        };
        let offsets = subtree.splice_into_with_clips([0.0, 0.0], false, true, &live_clips, &mut target, |_| 1, |_| None);
        subtree.splice_overlays(offsets, [0.0, 0.0], true, &live_clips, &mut target, |_| 1, |_| None);
        hits.set_transform_bands(hit_transforms, &transforms);
        hits.set_transform_offsets(&[(tx_id, [10.0, 5.0])]);
        let regions = hits.to_hit_test_regions();
        let mut tree = TreeBuilder::new(NodeId(1), NodeId(1));
        let mut a11y_bounds = std::collections::HashMap::new();
        subtree.emit_declared_a11y([0.0, 0.0], |id| (id == tx_id).then_some([10.0, 5.0]), &live_clips, &mut tree, &mut a11y_bounds);
        (hits, regions, tree.finish(Node::new(Role::Window)).update)
    };

    let (hits_a, regions_a, a11y_a) = splice(live_rect_a);
    let hit_target = |hits: &crate::OwnedHits<LocalHit, u8>, pt: [f32; 2]| {
        hits.resolve_press(pt, &[], None).hit().map(|(h, _)| h.target)
    };
    let node_bounds = |tree: &accesskit::TreeUpdate, id: NodeId| {
        tree.nodes.iter().find(|(nid, _)| *nid == id).and_then(|(_, n)| n.bounds())
    };

    assert_eq!(hit_target(&hits_a, [160.0, 85.0]), Some(overlay_overhang), "overlay overhang escapes inherited clip while keeping tx [10,5]");
    assert!(regions_a.opaque_hit_for([160.0, 85.0], ctk_scene::HitPointerKind::Mouse).is_some(), "HitTestRegions sees overlay overhang");
    assert_eq!(hit_target(&hits_a, [145.0, 40.0]), Some(overlay_inner_ok), "overlay inner clip keeps inside hit with tx [10,5]");
    assert_eq!(hit_target(&hits_a, [190.0, 40.0]), None, "overlay inner clip still cuts outside hit");
    assert_eq!(hit_target(&hits_a, [90.0, 35.0]), Some(after_hit), "post-overlay hit visible under live_rect_a");

    let ov_b = node_bounds(&a11y_a, n_overhang).expect("overlay a11y escapes outer clip");
    assert!((ov_b.x0 - 150.0).abs() < 0.5 && (ov_b.y0 - 75.0).abs() < 0.5, "overlay a11y keeps enclosing tx [10,5]: {ov_b:?}");
    assert!(node_bounds(&a11y_a, n_inner_ok).is_some(), "inner clip keeps inside a11y node");
    assert!(node_bounds(&a11y_a, n_inner_cut).is_some(), "ordinary inner paint clip preserves laid-out a11y bounds");

    let (hits_b, _, a11y_b) = splice(live_rect_b);
    assert_eq!(hit_target(&hits_b, [90.0, 35.0]), None, "second split band of live clip updates to live_rect_b");
    assert!(node_bounds(&a11y_b, n_after).is_none(), "second split band of live a11y clip updates to live_rect_b");
    assert_eq!(hit_target(&hits_b, [160.0, 85.0]), Some(overlay_overhang), "overlay still escapes updated live clip");
}

#[test]
fn growing_surface_scales_nested_clip_bands_with_its_hits() {
    use accesskit::{Node, NodeId, Role};
    use ctk_scene::{CornerCurve, Radii, Rect, ScrollTree, TransformId};
    use crate::retained::{SubtreeBuilder, SubtreeSpliceTarget};
    use crate::{ControlTransitions, Curve, LocalHit, MountGeneration, MountId, PaintCtx, SurfaceFrame, SurfaceMotion, Transition, TreeBuilder, WidgetId};

    let mount = MountId::new(WidgetId::next(), MountGeneration::INITIAL);
    let tx_id = TransformId::press_slot(1);
    let inner_hit = LocalHit::probe(mount, 1);
    let inner_node = NodeId(20);
    let transitions = std::cell::RefCell::new(ControlTransitions::<u8>::new());
    transitions.borrow_mut().set_current_owner(Some(1));
    let motion = SurfaceMotion {
        from: SurfaceFrame { scale: 0.5, opacity: 1.0, offset: [0.0, 0.0] },
        to: SurfaceFrame::SETTLED,
        enter: Transition::new(crate::AnimProp::Scale, Curve::Smoothstep, std::time::Duration::from_millis(100)),
        exit: Transition::new(crate::AnimProp::Scale, Curve::Smoothstep, std::time::Duration::from_millis(100)),
    };
    let mut builder: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(
        [400.0, 300.0], 1.0, true, crate::InteractionSnapshot::empty(), CornerCurve::SQUIRCLE,
    );
    {
        let mut ctx = PaintCtx::from_builder(&mut builder).with_transitions(&transitions, 1_000_000);
        ctx.popover_surface(1u64, motion, tx_id, [0.0, 0.0], |ctx| {
            ctx.with_clip(Rect::new(0.0, 0.0, 100.0, 100.0), Radii::uniform(40.0), |ctx| {
                ctx.hit_unconditional(Rect::new(0.0, 0.0, 200.0, 100.0), inner_hit);
                ctx.a11y(Some(NodeId(1)), inner_node, || {
                    let mut n = Node::new(Role::Button);
                    n.set_bounds(accesskit::Rect::new(0.0, 0.0, 200.0, 100.0));
                    n
                });
            });
        });
    }
    let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut list = ctk_scene::DisplayList::new(ctk_scene::Size::new(400.0, 300.0), 1.0);
    let mut clips = ctk_scene::ClipTree::new();
    let mut effects = ctk_scene::EffectTree::new();
    let mut scrolls = ScrollTree::new();
    let mut transforms = ctk_scene::TransformTree::new();
    let mut hits = crate::OwnedHits::new(CornerCurve::SQUIRCLE);
    let mut hit_transforms = Vec::new();
    let mut damage = Vec::new();
    let mut declared_scales = Vec::new();
    let mut declared_translations = Vec::new();
    let mut declared_settle_translations = Vec::new();
    let mut declared_opacities = Vec::new();
    let mut target = SubtreeSpliceTarget {
        list: &mut list, clips: &mut clips, effects: &mut effects, damage: &mut damage, scrolls: &mut scrolls,
        transforms: &mut transforms, hits: &mut hits, hit_transforms: &mut hit_transforms,
        declared_scales: &mut declared_scales, declared_translations: &mut declared_translations,
        declared_settle_translations: &mut declared_settle_translations, declared_opacities: &mut declared_opacities,
    };
    let _ = subtree.splice_into([0.0, 0.0], false, true, &mut target, |_| 1);
    hits.set_transform_bands(hit_transforms, &transforms);

    assert!(hits.resolve_press([25.0, 25.0], &[], None).hit().is_some(), "point inside scaled clip [0..50, 0..50] hits");
    assert!(hits.resolve_press([75.0, 25.0], &[], None).hit().is_none(), "point outside scaled clip [0..50] misses even though inside unscaled [0..100]");
    let regions = hits.to_hit_test_regions();
    for (corner, inside) in [([1.0, 1.0], false), ([49.0, 49.0], false), ([5.0, 5.0], true)] {
        assert_eq!(hits.resolve_press(corner, &[], None).hit().is_some(), inside, "the rounded clip shapes the press at {corner:?}");
        assert_eq!(regions.opaque_hit_for(corner, ctk_scene::HitPointerKind::Touch).is_some(), inside, "the presented regions agree at {corner:?}");
    }
    let vis = regions.visible_part(0);
    assert!((vis.width - 50.0).abs() < 1.0, "visible_part scales nested clip with surface: {vis:?}");
    let mut tree = TreeBuilder::new(NodeId(1), NodeId(1));
    let mut a11y_bounds = std::collections::HashMap::new();
    subtree.emit_declared_a11y([0.0, 0.0], |_| None, &[], &mut tree, &mut a11y_bounds);
    let update = tree.finish(Node::new(Role::Window)).update;
    let b = update.nodes.iter().find(|(id, _)| *id == inner_node).and_then(|(_, n)| n.bounds()).expect("scaled a11y node");
    assert!((b.x0 - 0.0).abs() < 1.0 && (b.x1 - 100.0).abs() < 1.0, "ordinary paint clip leaves scaled a11y layout bounds intact: {b:?}");
}

#[test]
fn ordinary_paint_clip_over_scrolled_slider_keeps_full_track_value_and_blocks_hidden_half() {
    use ctk_scene::{CornerCurve, Radii, Rect, ScrollNode, ScrollTree, Size, SyncedScrollOffset, TransformId};
    use crate::retained::{SubtreeBuilder, SubtreeSpliceTarget};
    use crate::{LocalHit, MountGeneration, MountId, PaintCtx, ScrollAreaKey, ScrollHitOffset, SliderGroup, SliderHit, WidgetId};

    let mount = MountId::new(WidgetId::next(), MountGeneration::INITIAL);
    let slider_hit = LocalHit::probe(mount, 1);
    let vp_hit = LocalHit::probe(mount, 2);
    let viewport = Rect::new(20.0, 20.0, 200.0, 120.0);
    let track = Rect::new(20.0, 40.0, 200.0, 20.0);
    let clip_left_half = Rect::new(20.0, 20.0, 100.0, 120.0);

    let build = |clipped: bool| {
        let mut builder: SubtreeBuilder<LocalHit, u8> = SubtreeBuilder::new(
            [400.0, 300.0], 1.0, false, crate::InteractionSnapshot::empty(), CornerCurve::SQUIRCLE,
        );
        {
            let mut ctx = PaintCtx::from_builder(&mut builder);
            let paint_scroll = |ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                let sid = ctx.out.scrolls.push(ScrollNode {
                    offset: SyncedScrollOffset::default(),
                    content_size: Size::new(200.0, 300.0),
                    viewport_size: Size::new(viewport.width, viewport.height),
                    transform: TransformId::ROOT,
                });
                ctx.out.hits.push_scroll_viewport_marked(viewport, sid, true, vp_hit);
                ctx.out.hits.push(track, true, Some(sid), slider_hit);
            };
            if clipped {
                ctx.with_clip(clip_left_half, Radii::ZERO, paint_scroll);
            } else {
                paint_scroll(&mut ctx);
            }
        }
        let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
        let mut list = ctk_scene::DisplayList::new(ctk_scene::Size::new(400.0, 300.0), 1.0);
        let mut clips = ctk_scene::ClipTree::new();
        let mut effects = ctk_scene::EffectTree::new();
        let mut scrolls = ScrollTree::new();
        let mut transforms = ctk_scene::TransformTree::new();
        let mut hits = crate::OwnedHits::new(CornerCurve::SQUIRCLE);
        let mut hit_transforms = Vec::new();
        let mut damage = Vec::new();
        let mut declared_scales = Vec::new();
        let mut declared_translations = Vec::new();
        let mut declared_settle_translations = Vec::new();
        let mut declared_opacities = Vec::new();
        let mut target = SubtreeSpliceTarget {
            list: &mut list, clips: &mut clips, effects: &mut effects, damage: &mut damage, scrolls: &mut scrolls,
            transforms: &mut transforms, hits: &mut hits, hit_transforms: &mut hit_transforms,
            declared_scales: &mut declared_scales, declared_translations: &mut declared_translations,
            declared_settle_translations: &mut declared_settle_translations, declared_opacities: &mut declared_opacities,
        };
        let _ = subtree.splice_into([0.0, 0.0], false, true, &mut target, |_| 1);
        hits.set_transform_bands(hit_transforms, &transforms);
        let bindings = hits.scroll_bindings(&scrolls, |h| (*h == vp_hit).then_some(ScrollAreaKey(1)));
        (hits, bindings)
    };

    let (unclipped, unclipped_bindings) = build(false);
    let (clipped, clipped_bindings) = build(true);
    assert_eq!(
        clipped_bindings.get(&ScrollAreaKey(1)).unwrap().viewport_rect,
        unclipped_bindings.get(&ScrollAreaKey(1)).unwrap().viewport_rect,
        "ordinary paint clip must not shrink the scroll viewport",
    );

    let scroll_offsets = |bindings: &crate::ScrollBindings<crate::RoutedHit<LocalHit, u8>>| {
        let mut out = Vec::<ScrollHitOffset>::new();
        bindings.fill_hit_offsets(|_| (Some(0.0), false), &mut out);
        out
    };
    let unclipped_scrolls = scroll_offsets(&unclipped_bindings);
    let clipped_scrolls = scroll_offsets(&clipped_bindings);

    let sample_slider = |hits: &crate::OwnedHits<LocalHit, u8>, scrolls: &[ScrollHitOffset], pt: [f32; 2]| -> Option<f32> {
        let (_, rect) = hits.resolve_press(pt, scrolls, None).hit().filter(|(h, _)| h.target == slider_hit)?;
        let mut group: SliderGroup<u32, (f32, f32)> = SliderGroup::with_filter(|_| true);
        let meta = (0.0_f32, 100.0_f32);
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [400.0, 300.0], 1_000_000);
        let resp = group.handle_pointer(
            &ev,
            Some(SliderHit { id: &1, track: rect, vertical: false, value: 0.0, meta: &meta }),
            || 1,
            |(lo, hi), _, frac| lo + (hi - lo) * frac,
            |_, _, v, _| Some(v),
        )?;
        resp.intents_vec().into_iter().next()
    };

    let visible_pt = [70.0, 50.0];
    let hidden_pt = [170.0, 50.0];
    assert_eq!(sample_slider(&clipped, &clipped_scrolls, visible_pt), Some(25.0));
    assert_eq!(sample_slider(&clipped, &clipped_scrolls, visible_pt), sample_slider(&unclipped, &unclipped_scrolls, visible_pt));
    assert_eq!(clipped.rect_of(&clipped_scrolls, &slider_hit), Some(track));
    assert_eq!(sample_slider(&clipped, &clipped_scrolls, hidden_pt), None, "hidden half under ordinary paint clip takes no press");
    assert_eq!(sample_slider(&unclipped, &unclipped_scrolls, hidden_pt), Some(75.0));

    let regions = clipped.to_hit_test_regions();
    assert_eq!(regions.visible_part(1), Rect::new(20.0, 40.0, 100.0, 20.0));
}

#[test]
fn hit_test_scrolled_with_walks_past_unmatched_top_hit_to_underlying_region() {
    let mut hits = crate::OwnedHits::<u8, u8>::new(ctk_scene::CornerCurve::SQUIRCLE);
    let row = Rect::new(10.0, 10.0, 200.0, 44.0);
    let badge = Rect::new(20.0, 14.0, 28.0, 28.0);
    hits.push(row, true, None, 1, 1);
    hits.push(badge, true, None, 1, 2);
    let found = hits.hit_test_scrolled_with([30.0, 20.0], &[], |_, _, &target, rect, _| (target == 1).then_some(rect));
    assert_eq!(found, Some(row));
}

#[test]
fn hit_regions_and_owned_hits_share_priority_selection_rule() {
    use ctk_scene::{CornerCurve, HitPointerKind, HitPriority, Rect, SurfaceId};
    use crate::retained::{SubtreeBuilder, SubtreeSpliceTarget};
    use crate::{PaintCtx, PressHitKind};

    let s_body = SurfaceId::session(1);
    let s_ctrl = SurfaceId::session(2);
    let s_conn = SurfaceId::session(3);
    let s_blk = SurfaceId::session(4);
    let mut builder: SubtreeBuilder<u8, u8> = SubtreeBuilder::new(
        [400.0, 120.0], 1.0, false, crate::InteractionSnapshot::empty(), CornerCurve::SQUIRCLE,
    );
    {
        let mut ctx = PaintCtx::from_builder(&mut builder);
        ctx.surface_body(crate::SurfaceSlot(1), crate::SurfaceShape::Rect(Rect::new(0.0, 0.0, 200.0, 100.0)), 1, |_, _| {});
        ctx.in_surface(crate::SurfaceSlot(2), |ctx| {
            ctx.hit_unconditional(Rect::new(0.0, 0.0, 100.0, 100.0), 2);
        });
        ctx.in_surface(crate::SurfaceSlot(3), |ctx| {
            ctx.connector_hit(crate::SurfaceShape::Rect(Rect::new(0.0, 0.0, 200.0, 100.0)), 3);
        });
        ctx.in_surface(crate::SurfaceSlot(4), |ctx| {
            ctx.block_content(Rect::new(0.0, 0.0, 300.0, 100.0), 4);
        });
        ctx.stamp_owner(1);
    }
    let subtree = builder.finish(1, None, Rect::ZERO, false, |_| 1);
    let mut list = ctk_scene::DisplayList::new(ctk_scene::Size::new(400.0, 120.0), 1.0);
    let mut clips = ctk_scene::ClipTree::new();
    let mut effects = ctk_scene::EffectTree::new();
    let mut scrolls = ctk_scene::ScrollTree::new();
    let mut transforms = ctk_scene::TransformTree::new();
    let mut hits = crate::OwnedHits::new(CornerCurve::SQUIRCLE);
    let mut hit_transforms = Vec::new();
    let mut damage = Vec::new();
    let mut declared_scales = Vec::new();
    let mut declared_translations = Vec::new();
    let mut declared_settle_translations = Vec::new();
    let mut declared_opacities = Vec::new();
    let mut target = SubtreeSpliceTarget {
        list: &mut list, clips: &mut clips, effects: &mut effects, damage: &mut damage, scrolls: &mut scrolls,
        transforms: &mut transforms, hits: &mut hits, hit_transforms: &mut hit_transforms,
        declared_scales: &mut declared_scales, declared_translations: &mut declared_translations,
        declared_settle_translations: &mut declared_settle_translations, declared_opacities: &mut declared_opacities,
    };
    let bind = |slot: crate::SurfaceSlot| Some(SurfaceId::session(slot.0 as u64));
    let _ = subtree.splice_into_with_clips([0.0, 0.0], false, true, &[], &mut target, |_| 1, &bind);
    let regions = hits.to_hit_test_regions();

    let p_ctrl = hits.resolve_press([50.0, 50.0], &[], None);
    let r_ctrl = regions.opaque_hit_for([50.0, 50.0], HitPointerKind::Mouse).expect("control hit");
    assert_eq!(p_ctrl.kind(), PressHitKind::Control);
    assert_eq!(p_ctrl.surface(), Some(s_ctrl));
    assert_eq!(r_ctrl.surface, Some(s_ctrl));
    assert_eq!(r_ctrl.priority, HitPriority::Control);

    let p_conn = hits.resolve_press([150.0, 50.0], &[], None);
    let r_conn = regions.opaque_hit_for([150.0, 50.0], HitPointerKind::Mouse).expect("connector hit");
    assert_eq!(p_conn.kind(), PressHitKind::Control);
    assert_eq!(p_conn.surface(), Some(s_conn));
    assert_eq!(r_conn.surface, Some(s_conn));
    assert_eq!(r_conn.priority, HitPriority::Connector);

    let p_blk = hits.resolve_press([250.0, 50.0], &[], None);
    let r_blk = regions.opaque_hit_for([250.0, 50.0], HitPointerKind::Mouse).expect("blocker hit");
    assert_eq!(p_blk.kind(), PressHitKind::Blocker);
    assert_eq!(r_blk.surface, Some(s_blk));
    assert_eq!(r_blk.priority, HitPriority::Blocker);
    let _ = s_body;
}

#[test]
fn reused_touch_id_gets_distinct_press_serial_and_rejects_stale_press_events() {
    let vp = [300.0, 100.0];
    let track = Rect::new(20.0, 20.0, 200.0, 24.0);
    let touch = PointerSource::Touch { id: 7 };

    let mut group: SliderGroup<u32, ()> = SliderGroup::with_filter(|_| true);
    let hit = |val| Some(SliderHit { id: &1u32, track, vertical: false, value: val, meta: &() });
    let mut press_serials = Vec::new();

    let p1 = crate::PressId::alloc(touch);
    let d1 = PointerEvent::from_source(touch, PointerPhase::Down, [70.0, 32.0], vp, 1).with_press_id(Some(p1));
    let u1 = PointerEvent::from_source(touch, PointerPhase::Up, [70.0, 32.0], vp, 2).with_press_id(Some(p1));
    let out1 = group.handle_pointer(&d1, hit(0.0), || 1, |_, _, f| f, |_, _, _, p| Some(p)).unwrap();
    press_serials.push(out1.intents_iter().next().copied().unwrap());
    let _ = group.handle_pointer(&u1, None, || 2, |_, _, f| f, |_, _, _, p| Some(p));
    assert!(!group.is_dragging());

    let p2 = crate::PressId::alloc(touch);
    assert!(p2.serial > p1.serial);
    let d2 = PointerEvent::from_source(touch, PointerPhase::Down, [120.0, 32.0], vp, 3).with_press_id(Some(p2));
    let out2 = group.handle_pointer(&d2, hit(0.25), || 3, |_, _, f| f, |_, _, _, p| Some(p)).unwrap();
    press_serials.push(out2.intents_iter().next().copied().unwrap());
    assert_eq!(press_serials, vec![p1, p2]);
    let value_after_d2 = group.optimistic_value(&1).unwrap();

    for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel] {
        let stale = PointerEvent::from_source(touch, phase, [200.0, 32.0], vp, 4).with_press_id(Some(p1));
        assert!(group.handle_pointer(&stale, None, || 4, |_, _, f| f, |_, _, _, p| Some(p)).is_none());
        assert!(group.is_dragging());
        assert_eq!(group.optimistic_value(&1), Some(value_after_d2));
    }

    let mut layouts = crate::retained::InputLayouts::<u32>::default();
    layouts.capture_for(p1, 1, Arc::new(100));
    layouts.retain_captures(|p| p != p1);
    layouts.capture_for(p2, 2, Arc::new(200));
    assert_eq!(layouts.captured_for(p1), None);
    assert_eq!(layouts.captured_for(p2).map(|l| **l), Some(200));
    layouts.retain_captures(|p| p != p1);
    assert_eq!(layouts.captured_for(p2).map(|l| **l), Some(200));
}

#[test]
fn cancel_matching_captures_only_cancels_matching_owner_and_preserves_other_presses() {
    struct CaptureComp {
        key: u8,
        events: Arc<std::sync::Mutex<Vec<(u8, PointerPhase)>>>,
    }
    impl Component for CaptureComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { self.key }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            self.events.lock().unwrap().push((self.key, ev.phase));
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }

    let vp = [400.0, 200.0];
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut comps: Components<CaptureComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1, 2], |k| CaptureComp { key: *k, events: Arc::clone(&log) });
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None, 1, 1);
    hits.push(Rect::new(200.0, 0.0, 100.0, 100.0), true, None, 2, 2);

    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let mouse_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [50.0, 50.0], vp, 1_000_000);
    let touch_down = PointerEvent::touch(1, PointerPhase::Down, [250.0, 50.0], vp, 2_000_000);
    let (mouse_src, touch_src) = (mouse_down.source, touch_down.source);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(mouse_down.pos, &[], Some(mouse_src)), &mut shell, mouse_down, |_, _| ());
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(touch_down.pos, &[], Some(touch_src)), &mut shell, touch_down, |_, _| ());
    let p_mouse = comps.active_press(mouse_src).unwrap();
    let p_touch = comps.active_press(touch_src).unwrap();
    assert!(comps.has_press_capture(p_mouse) && comps.has_press_capture(p_touch));

    let mut inputs = crate::retained::InputLayouts::<u8>::default();
    inputs.capture_for(p_mouse, 1, Arc::new(1));
    inputs.capture_for(p_touch, 1, Arc::new(2));

    let mut out = crate::WindowOutcome::default();
    assert!(crate::cancel_matching_captures(&mut comps, &mut shell, 3_000_000, |_, owner, _| *owner == 1, &mut out, |_| ()));
    inputs.retain_captures(|p| comps.has_press_capture(p));

    assert!(!comps.has_press_capture(p_mouse));
    assert!(comps.has_press_capture(p_touch));
    assert_eq!(inputs.captured_for(p_mouse), None);
    assert_eq!(inputs.captured_for(p_touch).map(|l| **l), Some(2));

    let mv = PointerEvent::touch(1, PointerPhase::Move, [260.0, 50.0], vp, 4_000_000);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(mv.pos, &[], Some(touch_src)), &mut shell, mv, |_, _| ());
    let up = PointerEvent::touch(1, PointerPhase::Up, [260.0, 50.0], vp, 5_000_000);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(up.pos, &[], Some(touch_src)), &mut shell, up, |_, _| ());
    assert!(!comps.has_press_capture(p_touch));
    let events = log.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            (1, PointerPhase::Down),
            (2, PointerPhase::Down),
            (1, PointerPhase::Cancel),
            (2, PointerPhase::Move),
            (2, PointerPhase::Up),
        ]
    );
}

#[test]
fn cancel_press_capture_cancels_only_target_touch_press_while_sibling_touch_keeps_id() {
    type TouchEvents = Arc<std::sync::Mutex<Vec<(u8, PointerPhase, Option<crate::PressId>)>>>;
    struct TouchComp {
        key: u8,
        events: TouchEvents,
    }
    impl Component for TouchComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { self.key }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            self.events.lock().unwrap().push((self.key, ev.phase, ev.press_id()));
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }

    let vp = [400.0, 200.0];
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut comps: Components<TouchComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1, 2], |k| TouchComp { key: *k, events: Arc::clone(&log) });
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None, 1, 1);
    hits.push(Rect::new(200.0, 0.0, 100.0, 100.0), true, None, 2, 2);

    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let src_a = PointerSource::Touch { id: 1 };
    let src_b = PointerSource::Touch { id: 2 };
    let press_a = crate::PressId::alloc(src_a);
    let press_b = crate::PressId::alloc(src_b);
    let down_a = PointerEvent::from_source(src_a, PointerPhase::Down, [50.0, 50.0], vp, 1_000_000).with_press_id(Some(press_a));
    let down_b = PointerEvent::from_source(src_b, PointerPhase::Down, [250.0, 50.0], vp, 2_000_000).with_press_id(Some(press_b));
    let _ = comps.dispatcher.start_capture(press_a, 1, &down_a);
    let _ = comps.dispatcher.start_capture(press_b, 2, &down_b);
    assert!(comps.has_press_capture(press_a) && comps.has_press_capture(press_b));

    let mut inputs = crate::retained::InputLayouts::<u8>::default();
    inputs.capture_for(press_a, 1, Arc::new(1));
    inputs.capture_for(press_b, 1, Arc::new(2));

    let mut out = crate::WindowOutcome::default();
    crate::cancel_press_capture(&mut comps, &mut shell, press_a, 3_000_000, &mut out, |_| ());
    inputs.retain_captures(|p| comps.has_press_capture(p));

    assert!(!comps.has_press_capture(press_a));
    assert!(comps.has_press_capture(press_b));
    assert_eq!(inputs.captured_for(press_a), None);
    assert_eq!(inputs.captured_for(press_b).map(|l| **l), Some(2));

    let mv_b = PointerEvent::from_source(src_b, PointerPhase::Move, [260.0, 50.0], vp, 4_000_000);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(mv_b.pos, &[], Some(src_b)), &mut shell, mv_b, |_, _| ());
    let up_b = PointerEvent::from_source(src_b, PointerPhase::Up, [260.0, 50.0], vp, 5_000_000);
    let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(up_b.pos, &[], Some(src_b)), &mut shell, up_b, |_, _| ());
    assert!(!comps.has_press_capture(press_b));
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            (1, PointerPhase::Cancel, Some(press_a)),
            (2, PointerPhase::Move, Some(press_b)),
            (2, PointerPhase::Up, Some(press_b)),
        ]
    );
}

#[test]
fn system_touch_cancel_keeps_moved_adjustment_without_seeding_tap_while_internal_cancel_restores() {
    type AdjustLog = Arc<std::sync::Mutex<Vec<(PointerPhase, [f32; 2], bool)>>>;
    struct AdjustComp {
        log: AdjustLog,
    }
    impl Component for AdjustComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            crate::LeafOffers::from(crate::GestureOffers::direct_surface()).with_tap(crate::TapBinding::CONTROL)
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            self.log.lock().unwrap().push((ev.phase, ev.pos, ev.is_double_click()));
            match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }

    let vp = [400.0, 200.0];
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut comps: Components<AdjustComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1], |_| AdjustComp { log: Arc::clone(&log) });
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 300.0, 100.0), true, None, 1, 1);

    let ms = 1_000_000u64;
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(1, PointerPhase::Down, [20.0, 20.0], vp, 10 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(1, PointerPhase::Move, [90.0, 20.0], vp, 20 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(1, PointerPhase::Cancel, [0.0, 0.0], vp, 30 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(2, PointerPhase::Down, [90.0, 20.0], vp, 60 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(2, PointerPhase::Up, [90.0, 20.0], vp, 70 * ms));
    {
        let recorded = log.lock().unwrap();
        assert_eq!(recorded[2], (PointerPhase::Up, [90.0, 20.0], false));
        assert!(!recorded[3].2 && !recorded[4].2);
    }

    log.lock().unwrap().clear();
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(3, PointerPhase::Down, [20.0, 20.0], vp, 500 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(3, PointerPhase::Cancel, [20.0, 20.0], vp, 510 * ms));
    assert_eq!(log.lock().unwrap().last().map(|e| e.0), Some(PointerPhase::Cancel));

    log.lock().unwrap().clear();
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(4, PointerPhase::Down, [20.0, 20.0], vp, 900 * ms));
    let _ = comps.route_pointer(&mut (), &hits, PointerEvent::touch(4, PointerPhase::Move, [90.0, 20.0], vp, 910 * ms));
    let p4 = comps.active_press(PointerSource::Touch { id: 4 }).unwrap();
    let _ = comps.cancel_press_now(p4, &mut (), 920 * ms);
    assert_eq!(log.lock().unwrap().last().map(|e| e.0), Some(PointerPhase::Cancel));
}

#[test]
fn idle_hover_and_pen_moves_leave_press_snapshot_vecs_unallocated() {
    struct IdleComp;
    impl Component for IdleComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, _: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            Update::ignored()
        }
    }

    let vp = [400.0, 200.0];
    let mut comps: Components<IdleComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1], |_| IdleComp);
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 200.0, 100.0), true, None, 1, 1);

    for (source, pos, t) in [
        (PointerSource::Mouse { button: MouseButton::Primary }, [40.0, 40.0], 1_000),
        (PointerSource::Pen { tool_id: 1 }, [60.0, 40.0], 2_000),
        (PointerSource::Mouse { button: MouseButton::Primary }, [300.0, 40.0], 3_000),
    ] {
        let _ = comps.route_pointer(&mut (), &hits, PointerEvent::from_source(source, PointerPhase::Move, pos, vp, t));
        let snap = comps.interaction_snapshot();
        assert_eq!(snap.pressed.capacity(), 0);
        assert_eq!(snap.contact.capacity(), 0);
        assert_eq!(comps.active_press(source), None);
        assert!(!comps.has_capture());
    }
}

#[test]
fn component_input_release_cancels_every_press_owned_by_the_same_component() {
    struct MultiCaptureComp {
        id: u8,
        cancelled: Vec<crate::PressId>,
    }
    impl Component for MultiCaptureComp {
        type Key = u8;
        type Target = u8;
        type Msg = crate::PressId;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { self.id }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<crate::PressId> {
            match input {
                crate::ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down => Update::consumed().with_capture_cursor(ctk_scene::CursorIcon::Grabbing),
                    PointerPhase::Move => Update::consumed(),
                    PointerPhase::Cancel => {
                        let press = ev.press_or_alloc();
                        self.cancelled.push(press);
                        Update::intent(press).with_release()
                    }
                    PointerPhase::Up | PointerPhase::Leave => Update::consumed().with_release(),
                },
                crate::ComponentInput::Key(..) => Update::consumed().with_release(),
                _ => Update::ignored(),
            }
        }
    }

    let vp = [400.0, 200.0];
    let mut comps: Components<MultiCaptureComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1, 2], |k| MultiCaptureComp { id: *k, cancelled: Vec::new() });
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None, 1, 1);
    hits.push(Rect::new(200.0, 0.0, 100.0, 100.0), true, None, 2, 2);
    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);

    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let touch = PointerSource::Touch { id: 1 };
    for (src, pos, t) in [(mouse, [40.0, 40.0], 1_000), (touch, [60.0, 40.0], 2_000)] {
        let ev = PointerEvent::from_source(src, PointerPhase::Down, pos, vp, t);
        let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(pos, &[], Some(src)), &mut shell, ev, |_, _| ());
    }
    let p_mouse = comps.active_press(mouse).unwrap();
    let p_touch = comps.active_press(touch).unwrap();
    assert_eq!(shell.desired_cursor(), ctk_scene::CursorIcon::Grabbing);

    let key = crate::KeyPress { keysym: crate::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: crate::KeyModifiers::default() };
    let out = crate::dispatch_component_input(
        &mut comps,
        &mut shell,
        &1,
        None,
        crate::ComponentInput::Key(&key, crate::KeyPhase::Down(None)),
        &[],
        3_000,
        |_, _| (),
    );

    assert!(!comps.has_press_capture(p_mouse));
    assert!(!comps.has_press_capture(p_touch));
    assert!(comps.pressed_of(p_mouse).is_none());
    assert!(comps.pressed_of(p_touch).is_none());
    assert_ne!(shell.desired_cursor(), ctk_scene::CursorIcon::Grabbing);
    let cancelled = &comps.get(&1).unwrap().cancelled;
    assert!(cancelled.contains(&p_mouse) && cancelled.contains(&p_touch) && cancelled.len() == 2,
        "both presses held by component 1 must receive a real Cancel: {cancelled:?}");
    let emitted: Vec<_> = out.ops.iter().filter_map(|op| match op {
        crate::UpdateOp::Intent(press) => Some(*press),
        _ => None,
    }).collect();
    assert!(emitted.contains(&p_mouse) && emitted.contains(&p_touch) && emitted.len() == 2,
        "Cancel intents from both presses must be returned: {emitted:?}");

    let pen = PointerSource::Pen { tool_id: 7 };
    for (src, pos, t) in [(mouse, [40.0, 40.0], 4_000), (pen, [240.0, 40.0], 5_000)] {
        let ev = PointerEvent::from_source(src, PointerPhase::Down, pos, vp, t);
        let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(pos, &[], Some(src)), &mut shell, ev, |_, _| ());
    }
    let p_pen = comps.active_press(pen).unwrap();
    let _ = crate::dispatch_component_input(
        &mut comps,
        &mut shell,
        &1,
        None,
        crate::ComponentInput::Key(&key, crate::KeyPhase::Down(None)),
        &[],
        6_000,
        |_, _| (),
    );
    assert!(comps.has_press_capture(p_pen));
    assert!(comps.get(&2).unwrap().cancelled.is_empty());
}

#[test]
fn cancelling_two_presses_at_once_releases_only_the_cancelled_sources_cursors() {
    struct CursorComp(u8);
    impl Component for CursorComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { self.0 }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            match ev.phase {
                PointerPhase::Down => {
                    if self.0 == 1 {
                        Update::consumed().with_capture_cursor(ctk_scene::CursorIcon::Grabbing)
                    } else {
                        Update::consumed().with_capture()
                    }
                }
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            }
        }
    }

    let vp = [400.0, 200.0];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None, 1, 1);
    hits.push(Rect::new(200.0, 0.0, 100.0, 100.0), true, None, 2, 2);

    let mut comps: Components<CursorComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1, 2], |k| CursorComp(*k));
    let mut shell: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let pen = PointerSource::Pen { tool_id: 2 };
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    for (src, pos, t) in [(pen, [240.0, 40.0], 1_000), (mouse, [40.0, 40.0], 2_000)] {
        let ev = PointerEvent::from_source(src, PointerPhase::Down, pos, vp, t);
        let _ = crate::dispatch_pointer_event(&mut comps, hits.resolve_press(pos, &[], Some(src)), &mut shell, ev, |_, _| ());
    }
    assert_eq!(shell.desired_cursor(), ctk_scene::CursorIcon::Grabbing);
    let mut out = crate::WindowOutcome::default();
    crate::cancel_active_capture(&mut comps, &mut shell, 3_000, &mut out, |_| ());
    assert!(!comps.has_capture());
    assert_eq!(shell.desired_cursor(), ctk_scene::CursorIcon::Default);

    let mut comps2: Components<CursorComp> = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps2.sync_order(&[1, 2], |k| CursorComp(*k));
    let mut shell2: crate::WindowShell<(), (), u8, u8> =
        crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let touch = PointerSource::Touch { id: 5 };
    for (src, pos, t) in [(mouse, [40.0, 40.0], 4_000), (touch, [240.0, 40.0], 5_000)] {
        let ev = PointerEvent::from_source(src, PointerPhase::Down, pos, vp, t);
        let _ = crate::dispatch_pointer_event(&mut comps2, hits.resolve_press(pos, &[], Some(src)), &mut shell2, ev, |_, _| ());
    }
    assert_eq!(shell2.desired_cursor(), ctk_scene::CursorIcon::Grabbing);
    let mut out2 = crate::WindowOutcome::default();
    assert!(crate::cancel_matching_captures(&mut comps2, &mut shell2, 6_000, |_, owner, _| *owner == 2, &mut out2, |_| ()));
    assert_eq!(shell2.desired_cursor(), ctk_scene::CursorIcon::Grabbing);
}

#[test]
fn replaced_touch_press_late_old_up_preserves_new_direct_group_for_pinch() {
    struct DirectChord {
        transforms: Arc<std::sync::Mutex<usize>>,
    }
    impl Component for DirectChord {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            (crate::GestureOffers::direct_surface() | crate::GestureOffers::TRANSFORM).into()
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            out.hit(Rect::new(0.0, 0.0, 300.0, 300.0), 1);
        }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                crate::ComponentInput::Pointer(ev, _) => match ev.phase {
                    PointerPhase::Down => Update::consumed().with_capture(),
                    PointerPhase::Move => Update::consumed(),
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                },
                crate::ComponentInput::ContactGesture(g) => {
                    if g.intent == contact_gestures::Intent::Transform {
                        *self.transforms.lock().unwrap() += 1;
                    }
                    Update::consumed()
                }
                _ => Update::ignored(),
            }
        }
    }

    let transforms = Arc::new(std::sync::Mutex::new(0usize));
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.sync_order(&[1], |_| DirectChord { transforms: Arc::clone(&transforms) });
    let mut shell = crate::WindowShell::<(), (), u8, u8>::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let vp = [300.0, 300.0];
    let mut assembly = crate::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_selected(&(), (vp, 1.0), 0, &mut assembly.splice_target(), |_| true, |_, _, _| {});
    let mut damage = crate::PodDamageTracker::default();
    let mut motion = crate::CompositorMotionState::new();
    let (_, hits) = assembly.finalize(vp, 0, true, 0, &mut damage, &mut motion);

    let send = |comps: &mut Components<DirectChord>, shell: &mut crate::WindowShell<(), (), u8, u8>, ev: PointerEvent| {
        let press = hits.resolve_press(ev.pos, &[], Some(ev.source));
        let _ = crate::dispatch_pointer_event(comps, press, shell, ev, |_, _| ());
    };
    let touch1 = PointerSource::Touch { id: 1 };
    send(&mut comps, &mut shell, PointerEvent::touch(1, PointerPhase::Down, [100.0, 150.0], vp, 10_000_000).with_device_ns(10_000_000));
    let p1 = comps.active_press(touch1).expect("first touch press");
    send(&mut comps, &mut shell, PointerEvent::touch(1, PointerPhase::Cancel, [100.0, 150.0], vp, 15_000_000).with_device_ns(15_000_000));
    send(&mut comps, &mut shell, PointerEvent::touch(1, PointerPhase::Down, [100.0, 150.0], vp, 20_000_000).with_device_ns(20_000_000));
    let p2 = comps.active_press(touch1).expect("replacement touch press");
    assert_ne!(p1, p2);

    send(&mut comps, &mut shell, PointerEvent::touch(1, PointerPhase::Up, [100.0, 150.0], vp, 25_000_000).with_device_ns(25_000_000).with_press_id(Some(p1)));
    assert_eq!(comps.active_press(touch1), Some(p2), "stale late Up of p1 must not end p2");

    send(&mut comps, &mut shell, PointerEvent::touch(2, PointerPhase::Down, [200.0, 150.0], vp, 30_000_000).with_device_ns(30_000_000));
    for step in 1..=5 {
        let d = step as f32 * 8.0;
        let t = (30 + step * 10) * 1_000_000;
        send(&mut comps, &mut shell, PointerEvent::touch(1, PointerPhase::Move, [100.0 - d, 150.0], vp, t).with_device_ns(t));
        send(&mut comps, &mut shell, PointerEvent::touch(2, PointerPhase::Move, [200.0 + d, 150.0], vp, t + 1_000_000).with_device_ns(t + 1_000_000));
    }
    assert!(*transforms.lock().unwrap() > 0, "second finger must still join replacement press p2 as a pinch after stale p1 Up");
}

#[test]
fn touch_zero_tap_does_not_end_direct_mouse_capture() {
    use crate::{Component, ComponentInput, Components, GestureOffers};
    use PointerPhase::{Down, Move, Up};

    const DIRECT: u8 = 1;
    const TAP: u8 = 2;

    #[derive(Default)]
    struct TouchZeroHost {
        direct: Vec<PointerPhase>,
        tap_activations: usize,
    }
    impl Component for TouchZeroHost {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 120., 120.), None, DIRECT);
            out.hit_raw(Rect::new(160., 0., 120., 120.), None, TAP);
        }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match *target {
                DIRECT => GestureOffers::direct_surface().into(),
                _ => GestureOffers::TAP.into(),
            }
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            let target = hit.map(|h| h.target);
            match target {
                Some(DIRECT) => {
                    self.direct.push(event.phase);
                    match event.phase {
                        Down => Update::consumed().with_capture(),
                        Move => Update::consumed(),
                        _ => Update::consumed().with_release(),
                    }
                }
                Some(TAP) => {
                    if event.phase == Up && event.activation().is_some() {
                        self.tap_activations += 1;
                    }
                    match event.phase {
                        Down => Update::consumed().with_capture(),
                        Move => Update::consumed(),
                        _ => Update::consumed().with_release(),
                    }
                }
                _ => Update::ignored(),
            }
        }
    }

    let vp = [320., 160.];
    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(TouchZeroHost::default());
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
    comps.build_scene(&(), vp, 1., &mut assembly.splice_target());
    let send = |comps: &mut Components<TouchZeroHost>, ev: PointerEvent| {
        let hit = assembly.hits.routed_hit_scrolled(ev.pos, &[]);
        let _ = comps.route_mounted_pointer(&mut (), &assembly.hits, &[], ev, hit);
    };

    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    send(&mut comps, PointerEvent::mouse(MouseButton::Primary, Down, [60., 60.], vp, 10_000_000).with_device_ns(10_000_000));
    let mouse_press = comps.active_press(mouse).expect("direct mouse capture");
    send(&mut comps, PointerEvent::touch(0, Down, [200., 60.], vp, 20_000_000).with_device_ns(20_000_000));
    send(&mut comps, PointerEvent::touch(0, Up, [200., 60.], vp, 30_000_000).with_device_ns(30_000_000));

    assert_eq!(comps.iter().next().unwrap().tap_activations, 1, "touch 0 tap must activate");
    assert_eq!(comps.active_press(mouse), Some(mouse_press), "touch 0 tap must not end direct mouse capture");
    assert_eq!(comps.active_press(PointerSource::Touch { id: 0 }), None, "touch 0 must not remain captured");

    send(&mut comps, PointerEvent::mouse(MouseButton::Primary, Move, [80., 60.], vp, 40_000_000).with_device_ns(40_000_000));
    send(&mut comps, PointerEvent::mouse(MouseButton::Primary, Up, [80., 60.], vp, 50_000_000).with_device_ns(50_000_000));
    assert_eq!(comps.iter().next().unwrap().direct, [Down, Move, Up], "direct mouse drag must continue to Move and Up");
    assert!(!comps.has_capture(), "no capture may remain after mouse Up");
}

#[test]
fn direct_control_veto_tap_cancels_pending_hold_while_non_vetoing_drift_still_holds() {
    use crate::{Component, ComponentInput, Components};
    use PointerPhase::{Down, Move, Up};

    const VETO_ON_DOWN: u8 = 1;
    const VETO_ON_MOVE: u8 = 2;
    const PLAIN_DRIFT: u8 = 3;

    #[derive(Default)]
    struct DirectHold {
        seen: Vec<String>,
    }
    impl Component for DirectHold {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 120., 120.), None, VETO_ON_DOWN);
            out.hit_raw(Rect::new(140., 0., 120., 120.), None, VETO_ON_MOVE);
            out.hit_raw(Rect::new(280., 0., 120., 120.), None, PLAIN_DRIFT);
        }
        fn holds_for_context(_: &(), _: &u8) -> bool { true }
        fn holds_from_mouse(_: &(), _: &u8) -> bool { true }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                ComponentInput::LongPress(_) => {
                    self.seen.push("Hold".into());
                    Update::consumed()
                }
                ComponentInput::Pointer(event, _) => {
                    self.seen.push(format!("{:?}", event.phase));
                    let target = hit.map(|h| h.target);
                    match event.phase {
                        Down => {
                            let u = Update::consumed().with_capture().with_long_press();
                            if target == Some(VETO_ON_DOWN) { u.veto_tap() } else { u }
                        }
                        Move => {
                            let u = Update::consumed();
                            if target == Some(VETO_ON_MOVE) { u.veto_tap() } else { u }
                        }
                        Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                    }
                }
                _ => Update::ignored(),
            }
        }
    }

    let mount = || {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(DirectHold::default());
        let mut assembly = crate::SceneAssembly::new(TransformTree::new(), [420., 200.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&(), [420., 200.], 1., &mut assembly.splice_target());
        (components, assembly)
    };
    let send = |(components, assembly): &mut (Components<DirectHold>, crate::SceneAssembly<u8, u8>), source: PointerSource, phase, pos: [f32; 2], ms: u64| {
        let ns = 1_000_000_000 + ms * 1_000_000;
        let event = PointerEvent::from_source(source, phase, pos, [420., 200.], ns).with_device_ns(ns);
        let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
        let _ = components.route_mounted_pointer(&mut (), &assembly.hits, &[], event, hit);
    };

    for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 1 }] {
        let mut mounted = mount();
        send(&mut mounted, source, Down, [40., 60.], 0);
        let ticks = mounted.0.tick_gesture(&mut (), 1_000_000_000 + 2 * crate::LONG_PRESS_NS);
        assert!(ticks.is_empty(), "{source:?}: veto_tap on Down must not arm hold");
        send(&mut mounted, source, Move, [60., 60.], 1_100);
        send(&mut mounted, source, Up, [60., 60.], 1_120);
        assert_eq!(mounted.0.iter().next().unwrap().seen, ["Down", "Move", "Up"], "{source:?}: veto_tap on Down");

        let mut mounted = mount();
        send(&mut mounted, source, Down, [180., 60.], 0);
        send(&mut mounted, source, Move, [200., 60.], 16);
        let ticks = mounted.0.tick_gesture(&mut (), 1_000_000_000 + 2 * crate::LONG_PRESS_NS);
        assert!(ticks.is_empty(), "{source:?}: veto_tap on Move must cancel pending hold");
        send(&mut mounted, source, Move, [220., 60.], 1_100);
        send(&mut mounted, source, Up, [220., 60.], 1_120);
        assert_eq!(mounted.0.iter().next().unwrap().seen, ["Down", "Move", "Move", "Up"], "{source:?}: drag continues after veto_tap on Move");

        let mut mounted = mount();
        send(&mut mounted, source, Down, [320., 60.], 0);
        send(&mut mounted, source, Move, [340., 60.], 16);
        let ticks = mounted.0.tick_gesture(&mut (), 1_000_000_000 + 2 * crate::LONG_PRESS_NS);
        assert_eq!(ticks.len(), 1, "{source:?}: non-vetoing drift inside expanded bounds must still hold");
        assert!(mounted.0.iter().next().unwrap().seen.iter().any(|s| s == "Hold"), "{source:?}: Hold delivered without veto_tap");
    }
}

#[test]
fn thirteenth_live_adjustment_changes_none_of_twelve_captured_presses() {
    use crate::{ComponentInput, GestureOffers};
    use PointerPhase::*;
    #[derive(Default)]
    struct Multi {
        seen: Vec<(PointerSource, PointerPhase)>,
    }
    impl Component for Multi {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            for target in 1..=13u8 {
                out.hit_raw(Rect::new(f32::from(target - 1) * 40., 0., 36., 80.), None, target);
            }
        }
        fn gesture_offers(_: &(), target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            if *target == 1 {
                (GestureOffers::direct_surface() | GestureOffers::MULTI_TAP).into()
            } else {
                GestureOffers::direct_slider(contact_gestures::Axis::Horizontal).into()
            }
        }
        fn shares_chord_target(_: &(), first: &u8, second: &u8) -> bool { first == second }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            self.seen.push((event.source, event.phase));
            match event.phase {
                Down => Update::consumed().with_capture(),
                Move => Update::consumed(),
                Up | Cancel | Leave => Update::consumed().with_release(),
            }
        }
    }

    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(Multi::default());
    let vp = [600., 120.];
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
    components.build_scene(&(), vp, 1., &mut assembly.splice_target());
    let send = |components: &mut Components<Multi>, source: PointerSource, phase, pos: [f32; 2], ms: u64| {
        let ns = 1_000_000_000 + ms * 1_000_000;
        let event = PointerEvent::from_source(source, phase, pos, vp, ns).with_device_ns(ns).with_live_adjustment(true);
        let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
        components.route_mounted_pointer(&mut (), &assembly.hits, &[], event, hit)
    };

    let sources: Vec<PointerSource> = (1..=10u64).map(|id| PointerSource::Touch { id })
        .chain([PointerSource::Pen { tool_id: 1 }, PointerSource::Mouse { button: MouseButton::Primary }])
        .collect();
    assert_eq!(sources.len(), crate::dispatch::MAX_CAPTURED_PRESSES);
    for (i, &source) in sources.iter().enumerate() {
        let x = i as f32 * 40. + 18.;
        let (_, tr) = send(&mut components, source, Down, [x, 40.], i as u64 + 1);
        assert!(matches!(tr, CaptureTransition::Started(..)), "press {i} must capture");
    }
    let before = components.iter().next().unwrap().seen.len();
    let thirteenth = PointerSource::Touch { id: 11 };
    for pos in [[12. * 40. + 18., 40.], [18., 40.]] {
        let (upd, tr) = send(&mut components, thirteenth, Down, pos, 20);
        assert!(!upd.consumed && tr == CaptureTransition::Unchanged, "thirteenth press must not capture or take over chord");
    }
    assert_eq!(components.iter().next().unwrap().seen.len(), before, "thirteenth press must change none of twelve");
    for (i, &source) in sources.iter().enumerate() {
        let x = i as f32 * 40. + 24.;
        let (m, _) = send(&mut components, source, Move, [x, 40.], 30 + i as u64);
        assert!(m.consumed, "press {i} must keep moving");
        let (u, tr) = send(&mut components, source, Up, [x, 40.], 50 + i as u64);
        assert!(u.consumed && matches!(tr, CaptureTransition::Released(_)), "press {i} must release cleanly");
    }
    assert!(!components.iter().next().unwrap().seen.iter().any(|(s, p)| *s == thirteenth || *p == Cancel));
}

#[test]
fn ambiguous_chord_takeover_drains_newcomer_and_preserves_both_partners() {
    use crate::{ComponentInput, GestureOffers};
    use PointerPhase::*;
    #[derive(Default)]
    struct TwoWheels {
        seen: Vec<(PointerSource, PointerPhase)>,
    }
    impl Component for TwoWheels {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            out.hit_raw(Rect::new(0., 0., 100., 100.), None, 1);
            out.hit_raw(Rect::new(140., 0., 100., 100.), None, 2);
        }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            (GestureOffers::direct_surface() | GestureOffers::MULTI_TAP | GestureOffers::TRANSFORM).into()
        }
        fn additional_contact_reach(_: &(), _: &u8, _: Rect) -> Option<Rect> { Some(Rect::new(0., 0., 240., 100.)) }
        fn shares_chord_target(_: &(), first: &u8, second: &u8) -> bool { first == second }
        fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            self.seen.push((event.source, event.phase));
            match event.phase {
                Down => Update::consumed().with_capture(),
                Move => Update::consumed(),
                Up | Cancel | Leave => Update::consumed().with_release(),
            }
        }
    }

    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    components.push(TwoWheels::default());
    let vp = [300., 120.];
    let mut assembly = crate::SceneAssembly::new(TransformTree::new(), vp, 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
    components.build_scene(&(), vp, 1., &mut assembly.splice_target());
    let mut send = |id: u64, phase, pos: [f32; 2], ms: u64, live: bool| {
        let ns = 1_000_000_000 + ms * 1_000_000;
        let event = PointerEvent::touch(id, phase, pos, vp, ns).with_device_ns(ns).with_live_adjustment(live);
        let hit = assembly.hits.routed_hit_scrolled(event.pos, &[]);
        components.route_mounted_pointer(&mut (), &assembly.hits, &[], event, hit)
    };

    assert!(matches!(send(1, Down, [50., 50.], 0, true).1, CaptureTransition::Started(..)));
    assert!(matches!(send(2, Down, [190., 50.], 10, true).1, CaptureTransition::Started(..)));
    let (amb_down, amb_tr) = send(3, Down, [120., 50.], 20, false);
    assert!(amb_down.consumed && amb_tr == CaptureTransition::Unchanged);
    assert!(send(3, Move, [122., 50.], 30, false).0.consumed);
    assert!(send(3, Up, [122., 50.], 40, false).0.consumed);
    assert!(send(1, Move, [52., 50.], 50, true).0.consumed);
    assert!(send(2, Move, [192., 50.], 55, true).0.consumed);
    assert!(matches!(send(1, Up, [52., 50.], 60, true).1, CaptureTransition::Released(_)));
    assert!(matches!(send(2, Up, [192., 50.], 65, true).1, CaptureTransition::Released(_)));

    let seen = &components.iter().next().unwrap().seen;
    assert!(!seen.iter().any(|(s, _)| *s == PointerSource::Touch { id: 3 }), "ambiguous newcomer must be drained: {seen:?}");
    assert!(!seen.iter().any(|(_, p)| *p == Cancel), "neither chord partner may be cancelled: {seen:?}");
    assert_eq!(seen.iter().filter(|(s, p)| *s == PointerSource::Touch { id: 1 } && *p == Up).count(), 1);
    assert_eq!(seen.iter().filter(|(s, p)| *s == PointerSource::Touch { id: 2 } && *p == Up).count(), 1);
}

#[test]
fn waiting_pen_first_press_activates_once_past_slop_keeps_scroll_and_discards_on_end_or_retirement() {
    use crate::{ComponentInput, GestureOffers};
    use PointerPhase::*;

    const SLIDER: u8 = 1;
    const SCROLL: u8 = 2;

    type RecordedEvent = (PointerSource, PointerPhase, [f32; 2], Option<crate::PressId>, u8);
    struct WaitComp {
        scroll: ScrollView,
        binding: crate::ScrollBinding,
        events: Vec<RecordedEvent>,
        holds: usize,
    }
    impl Component for WaitComp {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = bool;
        type EventCtx<'a> = crate::ScrollBinding;
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, inputs: &mut crate::BuildInputs<'_, '_, Self>, out: &mut crate::PaintCtx<'_, u8, u8>) {
            let show_slider = inputs.read(|show| *show);
            let sid = out.out.scrolls.push(ScrollNode {
                offset: SyncedScrollOffset::default(),
                content_size: Size::new(240.0, 500.0),
                viewport_size: Size::new(240.0, 200.0),
                transform: TransformId::ROOT,
            });
            self.binding.scroll_id = sid;
            out.out.hits.push_scroll_viewport_marked(Rect::new(0., 0., 240., 200.), sid, true, SCROLL);
            let prev = out.out.hits.active_parent.replace(out.out.hits.len() - 1);
            if show_slider {
                out.hit_raw(Rect::new(20., 60., 200., 40.), Some(sid), SLIDER);
            }
            out.out.hits.active_parent = prev;
        }
        fn scroll_area(ctx: &crate::ScrollBinding, target: &u8) -> Option<crate::ScrollBinding> {
            (*target == SCROLL).then_some(*ctx)
        }
        fn scroll_view<'a, 'b>(&'a mut self, _: &'a mut crate::ScrollBinding, target: &u8) -> Option<&'a mut ScrollView> {
            (*target == SCROLL).then_some(&mut self.scroll)
        }
        fn gesture_offers(_: &crate::ScrollBinding, target: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match *target {
                SLIDER => crate::LeafOffers::gestures(GestureOffers::adjust(crate::DragClaim::Horizontal))
                    .with_tap(crate::TapBinding::CONTROL),
                _ => crate::LeafOffers::default(),
            }
        }
        fn holds_for_context(_: &crate::ScrollBinding, target: &u8) -> bool { *target == SLIDER }
        fn handle(&mut self, _: &mut crate::ScrollBinding, hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                ComponentInput::LongPress(_) => {
                    self.holds += 1;
                    Update::consumed()
                }
                ComponentInput::Pointer(event, _) => {
                    self.events.push((event.source, event.phase, event.pos, event.press_id(), event.click_count()));
                    let _ = hit;
                    match event.phase {
                        Down => Update::consumed().with_capture().with_long_press(),
                        Move => Update::consumed(),
                        Up | Cancel | Leave => Update::consumed().with_release(),
                    }
                }
                _ => Update::ignored(),
            }
        }
    }

    let make = || {
        let mut transforms = TransformTree::new();
        let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let mut scrolls = ScrollTree::new();
        let sid = scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::default(),
            content_size: Size::new(240.0, 500.0),
            viewport_size: Size::new(240.0, 200.0),
            transform: tx,
        });
        let binding = crate::ScrollBinding {
            built_offset_y: 0.0,
            scroll_id: sid,
            transform_id: tx,
            viewport_rect: Rect::new(0., 0., 240., 200.),
            max_scroll_y: 300.0,
            axis: contact_gestures::Axis::Vertical,
        };
        let mut scroll = ScrollView::new(ScrollAreaKey(7));
        scroll.on_binding(binding, crate::LayoutPhase::Stable);
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(WaitComp { scroll, binding, events: Vec::new(), holds: 0 });
        let vp = [240., 200.];
        let mut assembly = crate::SceneAssembly::new(transforms, vp, 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(&true, vp, 1., &mut assembly.splice_target());
        let built_binding = components.get(&1).unwrap().binding;
        components.get_mut(&1).unwrap().scroll.on_binding(built_binding, crate::LayoutPhase::Stable);
        (components, assembly, built_binding, vp)
    };
    let send = |(c, a, b, vp): &mut (Components<WaitComp>, crate::SceneAssembly<u8, u8>, crate::ScrollBinding, [f32; 2]), id: u64, phase: PointerPhase, pos: [f32; 2], ms: u64, palm: crate::PalmTouch| {
        let ns = 1_000_000_000 + ms * 1_000_000;
        let ev = PointerEvent::touch(id, phase, pos, *vp, ns)
            .with_device_ns(ns)
            .with_live_adjustment(phase == Down)
            .with_palm(palm);
        let hit = a.hits.routed_hit_scrolled(ev.pos, &[]);
        c.route_mounted_pointer(b, &a.hits, &[], ev, hit)
    };

    let mut m = make();
    let _ = send(&mut m, 1, Down, [100., 80.], 10, crate::PalmTouch::WAIT_FOR_SLOP);
    assert!(!m.0.has_capture(), "waiting press must not capture before slop");
    let _ = send(&mut m, 1, Move, [103., 80.], 20, crate::PalmTouch::NONE);
    assert!(m.0.tick_gesture(&mut m.2, 1_000_000_000 + 800 * 1_000_000).is_empty(), "waiting press must not hold");
    let _ = send(&mut m, 1, Up, [103., 80.], 850, crate::PalmTouch::NONE);
    assert!(m.0.iter().next().unwrap().events.is_empty() && m.0.iter().next().unwrap().holds == 0);
    let _ = send(&mut m, 2, Down, [100., 80.], 900, crate::PalmTouch::NONE);
    let _ = send(&mut m, 2, Up, [100., 80.], 910, crate::PalmTouch::NONE);
    assert_eq!(m.0.iter().next().unwrap().events.iter().map(|e| (e.1, e.4)).collect::<Vec<_>>(), [(Down, 0), (Up, 1)],
        "waiting lift inside slop must not seed a double tap (tap count stays 1, not 2)");
    m.0.get_mut(&1).unwrap().events.clear();
    let _ = send(&mut m, 20, Down, [100., 80.], 1500, crate::PalmTouch::NONE);
    let _ = send(&mut m, 20, Move, [124., 80.], 1510, crate::PalmTouch::NONE);
    let _ = send(&mut m, 20, Up, [124., 80.], 1520, crate::PalmTouch::NONE);
    assert_eq!(m.0.iter().next().unwrap().events.iter().map(|e| e.1).collect::<Vec<_>>(), [Down, Move, Up],
        "next fresh drag works after waiting lift");

    let mut m = make();
    let _ = send(&mut m, 3, Down, [100., 80.], 10, crate::PalmTouch::WAIT_FOR_SLOP);
    let wait_press = m.0.active_press(PointerSource::Touch { id: 3 }).expect("waiting press id");
    let _ = send(&mut m, 3, Move, [104., 80.], 700, crate::PalmTouch::NONE);
    assert!(m.0.iter().next().unwrap().events.is_empty());
    let _ = send(&mut m, 3, Move, [122., 80.], 720, crate::PalmTouch::NONE);
    let _ = send(&mut m, 3, Move, [100., 80.], 730, crate::PalmTouch::NONE);
    let _ = send(&mut m, 3, Up, [100., 80.], 740, crate::PalmTouch::NONE);
    let comp = m.0.iter().next().unwrap();
    assert_eq!(comp.holds, 0, "resting inside slop then moving past slop must not fire a hold");
    assert_eq!(comp.events.len(), 4, "activates once with origin Down, full-displacement Move, return Move, Up: {:?}", comp.events);
    assert_eq!(comp.events[0], (PointerSource::Touch { id: 3 }, Down, [100., 80.], Some(wait_press), 0));
    assert_eq!(comp.events[1], (PointerSource::Touch { id: 3 }, Move, [122., 80.], Some(wait_press), 0));
    assert_eq!(comp.events[2], (PointerSource::Touch { id: 3 }, Move, [100., 80.], Some(wait_press), 0));
    assert_eq!(comp.events[3], (PointerSource::Touch { id: 3 }, Up, [100., 80.], Some(wait_press), 0));

    let mut m = make();
    let _ = send(&mut m, 4, Down, [100., 80.], 10, crate::PalmTouch::WAIT_FOR_SLOP);
    let (mv_upd, _) = send(&mut m, 4, Move, [100., 56.], 20, crate::PalmTouch::NONE);
    assert!(mv_upd.effects_iter().any(|e| matches!(e, Effect::ScrollTo(ScrollAreaKey(7), y) if *y > 10.0)), "vertical move past slop wins scroll chain: {:?}", mv_upd.effects_vec());
    assert!(m.0.iter().next().unwrap().events.is_empty(), "vertical scroll must not activate horizontal slider");

    let mut m = make();
    let _ = send(&mut m, 5, Down, [100., 80.], 10, crate::PalmTouch::WAIT_FOR_SLOP);
    let mut rebuilt = crate::SceneAssembly::new(TransformTree::new(), m.3, 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
    m.0.build_scene(&false, m.3, 1., &mut rebuilt.splice_target());
    assert!(!rebuilt.hits.contains_owned_target(&1, &SLIDER));
    m.0.reconcile_long_press_target(&rebuilt.hits);
    m.1 = rebuilt;
    let _ = send(&mut m, 5, Move, [130., 80.], 20, crate::PalmTouch::NONE);
    let _ = send(&mut m, 5, Up, [130., 80.], 30, crate::PalmTouch::NONE);
    assert!(m.0.iter().next().unwrap().events.is_empty(), "retired waiting target discards press and drains late tails");

    let mut m = make();
    let _ = send(&mut m, 6, Down, [100., 80.], 10, crate::PalmTouch::NONE);
    let _ = send(&mut m, 6, Move, [130., 80.], 20, crate::PalmTouch::NONE);
    let p6 = m.0.active_press(PointerSource::Touch { id: 6 }).expect("captured press");
    let _ = send(&mut m, 6, Cancel, [130., 80.], 30, crate::PalmTouch::ROLLBACK);
    assert_eq!(m.0.take_intentional_cancel(), Some(p6), "PalmTouch::ROLLBACK must mark intentional cancel");
    assert_eq!(m.0.iter().next().unwrap().events.last().map(|e| e.1), Some(Cancel), "PalmTouch::ROLLBACK must bypass dropped_adjustment and deliver Cancel");
}
