use super::*;

#[test]
fn membership_uses_measured_positions_and_only_known_terminal_contacts() {
    let mut contacts = Contacts::default();
    let policy = Policy::logical(1.);
    contacts.contact(1, Phase::Down, None, 1, policy, true);
    assert!(!contacts.active());
    contacts.contact(1, Phase::Down, Some([40., 30.]), 1, policy, true);
    contacts.contact(2, Phase::Down, Some([80., 30.]), 2, policy, true);
    contacts.contact(1, Phase::Move, None, 3, policy, true);
    contacts.contact(3, Phase::Cancel, None, 4, policy, true);
    assert_eq!(contacts.contact_position(1), Some([40., 30.]));
    assert_eq!(contacts.contact(1, Phase::Up, None, 5, policy, true), None);
    assert!(contacts.only(2));
    assert_eq!(contacts.repeat_deadline(), None);
    assert_eq!(contacts.contact(2, Phase::Up, None, 6, policy, true), Some(Intent::Tap(2)));
    assert!(contacts.released_pair().is_some());
    assert_eq!(contacts.contact(2, Phase::Up, None, 7, policy, true), None);
    assert!(contacts.released_pair().is_none());
}

#[test]
fn coalesced_downs_use_the_latest_device_down_to_arm_a_hold_and_lifting_stops_it() {
    let mut contacts = Contacts::default();
    let policy = Policy { hold_ms: 200, double_tap_ms: 300, slop: 5. };
    contacts.contact(1, Phase::Down, Some([0., 0.]), 40_000_000, policy, true);
    contacts.contact(2, Phase::Down, Some([20., 0.]), 20_000_000, policy, true);
    assert_eq!(contacts.repeat_deadline(), Some(240_000_000));
    assert_eq!(contacts.advance(239_999_999), None);
    assert_eq!(contacts.advance(240_000_000), Some(Intent::Hold));
    contacts.contact(1, Phase::Up, None, 260_000_000, policy, true);
    assert_eq!(contacts.advance(500_000_000), None);
    assert_eq!(contacts.contact(2, Phase::Up, None, 510_000_000, policy, true), None);
}

#[test]
fn explicit_cancellation_and_scope_rejection_survive_missing_terminal_positions() {
    for cancelled in [false, true] {
        let mut contacts = Contacts::default();
        let policy = Policy::logical(1.);
        contacts.contact(1, Phase::Down, Some([0., 0.]), 1, policy, true);
        contacts.contact(2, Phase::Down, Some([40., 0.]), 2, policy, cancelled);
        contacts.contact(1, if cancelled { Phase::Cancel } else { Phase::Up }, None, 3, policy, true);
        assert_eq!(contacts.contact(2, Phase::Move, Some([90., 0.]), 4, policy, true), None);
        assert!(contacts.transform().is_none());
        assert_eq!(contacts.contact(2, Phase::Up, None, 5, policy, true), None);
        assert_eq!(contacts.repeat_deadline(), None);
        assert!(!contacts.active());
        contacts.contact(4, Phase::Down, Some([20., 10.]), 10, policy, true);
        assert_eq!(contacts.contact(4, Phase::Up, None, 11, policy, true), Some(Intent::Tap(1)));
    }
}

#[path = "../../ctk-runtime/tests/support/count_allocations.rs"]
mod allocations;

#[test]
fn repeated_touch_streams_do_not_allocate_on_contact_samples() {
    let mut contacts = Contacts::default();
    let policy = Policy::logical(1.);
    let (_, allocations) = allocations::count_heap_allocs(|| {
        for stream in 1..=128 {
            let ns = stream * 1000;
            for phase in [Phase::Down, Phase::Move, Phase::Up] {
                for id in 1..=4 {
                    let pos = [42. * id as f32, if phase == Phase::Down { 0. } else { 20. }];
                    std::hint::black_box(contacts.contact(id, phase, Some(pos), ns + id, policy, true));
                }
            }
        }
    });
    assert_eq!(allocations, 0);
}

#[test]
fn a_contact_joins_a_chord_only_while_the_recognizer_can_still_make_one() {
    const T0: u64 = 1_000_000_000;
    let policy = Policy { hold_ms: 200, double_tap_ms: 300, slop: 5. };
    let pressed = || {
        let mut contacts = Contacts::default();
        contacts.contact(1, Phase::Down, Some([0., 0.]), T0, policy, true);
        contacts
    };

    let mut quick = pressed();
    assert_eq!(quick.joinable_at(T0 + 300_000_000), Joinable::AnyChord);
    quick.contact(2, Phase::Down, Some([40., 0.]), T0 + 300_000_000, policy, true);
    quick.contact(1, Phase::Up, None, T0 + 310_000_000, policy, true);
    assert_eq!(quick.contact(2, Phase::Up, None, T0 + 320_000_000, policy, true), Some(Intent::Tap(2)));

    let mut late = pressed();
    assert_eq!(late.joinable_at(T0 + 501_000_000), Joinable::Transform);
    late.contact(2, Phase::Down, Some([40., 0.]), T0 + 501_000_000, policy, true);
    assert_eq!(late.contact(2, Phase::Move, Some([80., 0.]), T0 + 510_000_000, policy, true), Some(Intent::Transform));

    let mut dragged = pressed();
    dragged.contact(1, Phase::Move, Some([20., 0.]), T0 + 10_000_000, policy, true);
    assert_eq!(dragged.joinable_at(T0 + 20_000_000), Joinable::Nothing);

    let mut held = pressed();
    assert_eq!(held.advance(T0 + 200_000_000), Some(Intent::Hold));
    assert_eq!(held.joinable_at(T0 + 210_000_000), Joinable::Nothing);
    assert_eq!(Contacts::default().joinable_at(0), Joinable::Nothing);
}

#[test]
fn control_motion_keeps_hold_and_long_tap_inside_bounds_and_keeps_scroll_watch_after_exit() {
    let policy = Policy::logical(1.);
    let mut tap = Contacts::default();
    tap.contact_control(1, Phase::Down, Some([10., 10.]), 1_000, policy, ControlMotion::Eligible);
    assert_eq!(tap.contact_control(1, Phase::Move, Some([24., 10.]), 100_000_000, policy, ControlMotion::Eligible), None);
    assert!(tap.repeat_deadline().is_some(), "eligible drift inside control must not erase hold");
    assert!(!tap.moved());
    assert_eq!(tap.contact_control(1, Phase::Up, Some([24., 10.]), 700_001_000, policy, ControlMotion::Eligible), Some(Intent::Tap(1)));

    let mut exit_then_scroll = Contacts::default();
    exit_then_scroll.contact_control(1, Phase::Down, Some([10., 10.]), 1_000, policy, ControlMotion::Eligible);
    assert_eq!(exit_then_scroll.contact_control(1, Phase::Move, Some([80., 10.]), 20_000_000, policy, ControlMotion::Left), None);
    assert_eq!(exit_then_scroll.repeat_deadline(), None);
    assert_eq!(exit_then_scroll.decided(), None);
    assert_eq!(
        exit_then_scroll.contact_control(1, Phase::Move, Some([80., 30.]), 40_000_000, policy, ControlMotion::Drag(Axis::Vertical)),
        Some(Intent::Drag(Axis::Vertical))
    );
    assert_eq!(exit_then_scroll.contact_control(1, Phase::Up, Some([80., 30.]), 50_000_000, policy, ControlMotion::Drag(Axis::Vertical)), None);

    let mut terminal_exit = Contacts::default();
    terminal_exit.contact_control(1, Phase::Down, Some([10., 10.]), 1_000, policy, ControlMotion::Eligible);
    assert_eq!(terminal_exit.contact_control(1, Phase::Up, Some([10., 60.]), 20_000_000, policy, ControlMotion::Drag(Axis::Vertical)), None);
    assert_eq!(terminal_exit.decided(), None);

    let mut rebased = Contacts::default();
    rebased.contact_control(1, Phase::Down, Some([10., 10.]), 1_000, policy, ControlMotion::Eligible);
    rebased.contact_control(1, Phase::Move, Some([22., 10.]), 20_000_000, policy, ControlMotion::Eligible);
    assert_eq!(rebased.advance(400_001_000), Some(Intent::Hold));
    rebased.rebase_origin(1, [22., 10.]);
    assert!(!rebased.moved());
    rebased.contact_control(1, Phase::Move, Some([25., 10.]), 420_000_000, policy, ControlMotion::Eligible);
    assert!(!rebased.moved(), "3pt jitter from rebased hold origin must not move");
    rebased.contact_control(1, Phase::Move, Some([30., 10.]), 440_000_000, policy, ControlMotion::Eligible);
    assert!(rebased.moved(), "8pt move from rebased hold origin lifts");
}

#[test]
fn default_hold_is_400ms_and_chord_window_stays_500ms() {
    let policy = Policy::logical(1.);
    let mut held = Contacts::default();
    held.contact(1, Phase::Down, Some([10., 10.]), 1_000_000, policy, true);
    assert_eq!(held.repeat_deadline(), Some(401_000_000));
    assert_eq!(held.advance(400_999_999), None);
    assert_eq!(held.advance(401_000_000), Some(Intent::Hold));

    let resolved = Policy::resolve(Some(8.4), Some(20), Some(2500), Some(320), 1.0);
    assert_eq!(resolved, Policy { hold_ms: 2500, double_tap_ms: 320, slop: 8.4 });
    assert!((resolved.scaled(2.5).slop - 21.0).abs() < 1e-4);

    let portal = Policy::resolve(None, Some(14), None, Some(39), 2.0);
    assert_eq!(portal, Policy { hold_ms: DEFAULT_HOLD_MS, double_tap_ms: DEFAULT_DOUBLE_TAP_MS, slop: 28.0 });

    let invalid = Policy::resolve(Some(f32::NAN), Some(0), Some(0), Some(0), 0.0);
    assert_eq!(invalid, Policy::logical(1.0));
}

#[test]
fn tap_sequence_enforces_slop_time_distance_devices_and_triple_tap() {
    let ms = 1_000_000u64;
    let policy = Policy::logical(1.0);
    let hold_ns = policy.hold_ns();
    let touch_spec = TapSpec {
        clock: TapClock::UpToDown,
        min_gap_ns: MIN_DOUBLE_TAP_NS,
        max_gap_ns: DEFAULT_DOUBLE_TAP_NS,
        max_hold_ns: hold_ns,
        distance: 100.0,
        inclusive_distance: false,
        axis: None,
        slop: TapSlop::Inclusive(8.0),
        max_count: 2,
    };

    for (move_dx, up_dx, expect_match, label) in [
        (7.99, 7.99, true, "s-eps"),
        (8.0, 8.0, true, "exact s"),
        (8.01, 8.01, false, "s+eps"),
        (8.01, 0.0, false, "s+eps return to origin"),
        (0.0, 8.01, false, "up only past s"),
    ] {
        let mut seq = TapSequence::new();
        assert_eq!(seq.down(1u8, TapDevice::Touch, 1, [10.0, 10.0], 10 * ms, touch_spec), None);
        seq.moved(TapDevice::Touch, 1, [10.0 + move_dx, 10.0], 20 * ms);
        assert_eq!(seq.up(TapDevice::Touch, 1, [10.0 + up_dx, 10.0], 30 * ms, true), None);
        let hit = seq.down(1u8, TapDevice::Touch, 2, [20.0, 10.0], 130 * ms, touch_spec);
        assert_eq!(hit.is_some(), expect_match, "{label}");
    }

    for (gap_ms, expect_match) in [(39, false), (40, true), (300, true), (301, false)] {
        let mut seq = TapSequence::new();
        assert_eq!(seq.down(1u8, TapDevice::Touch, 1, [10.0, 10.0], 100 * ms, touch_spec), None);
        assert_eq!(seq.up(TapDevice::Touch, 1, [10.0, 10.0], 450 * ms, true), None);
        let hit = seq.down(1u8, TapDevice::Touch, 2, [109.9, 10.0], (450 + gap_ms) * ms, touch_spec);
        assert_eq!(hit.is_some(), expect_match, "gap={gap_ms}ms after long first press");
    }

    let mut seq = TapSequence::new();
    assert_eq!(seq.down(1u8, TapDevice::Touch, 1, [10.0, 10.0], 100 * ms, touch_spec), None);
    assert_eq!(seq.up(TapDevice::Touch, 1, [10.0, 10.0], 120 * ms, true), None);
    let hit = seq.down(1u8, TapDevice::Touch, 2, [20.0, 10.0], 220 * ms, touch_spec);
    assert_eq!(hit, Some(TapHit { count: 2, first: [10.0, 10.0], down: [20.0, 10.0] }));
    assert_eq!(seq.up(TapDevice::Touch, 2, [20.0, 10.0], 1_500 * ms, true), None);
    assert_eq!(seq.down(1u8, TapDevice::Touch, 3, [20.0, 10.0], 1_560 * ms, touch_spec), None);

    let mut seq = TapSequence::new();
    assert_eq!(seq.down(1u8, TapDevice::Touch, 1, [10.0, 10.0], 100 * ms, touch_spec), None);
    assert_eq!(seq.down(1u8, TapDevice::Touch, 2, [10.0, 10.0], 200 * ms, touch_spec), None);
    assert_eq!(seq.up(TapDevice::Touch, 2, [10.0, 10.0], 210 * ms, true), None);
    assert_eq!(seq.down(1u8, TapDevice::Pen, 0, [10.0, 10.0], 280 * ms, touch_spec), None);

    let text_spec = TapSpec { max_count: 3, ..touch_spec };
    let mut text = TapSequence::new();
    assert_eq!(text.down(1u8, TapDevice::Touch, 1, [10.0, 10.0], 10 * ms, text_spec), None);
    assert_eq!(text.up(TapDevice::Touch, 1, [10.0, 10.0], 20 * ms, true), None);
    assert_eq!(text.down(1u8, TapDevice::Touch, 2, [20.0, 10.0], 100 * ms, text_spec).map(|h| h.count), Some(2));
    assert_eq!(text.up(TapDevice::Touch, 2, [20.0, 10.0], 120 * ms, true), None);
    assert_eq!(text.down(1u8, TapDevice::Touch, 3, [30.0, 10.0], 200 * ms, text_spec).map(|h| h.count), Some(3));
    assert_eq!(text.up(TapDevice::Touch, 3, [30.0, 10.0], 220 * ms, true), None);
    assert_eq!(text.down(1u8, TapDevice::Touch, 4, [30.0, 10.0], 300 * ms, text_spec), None);

    let mouse_spec = TapSpec {
        clock: TapClock::UpToUp,
        min_gap_ns: 0,
        max_gap_ns: DEFAULT_DOUBLE_CLICK_NS,
        max_hold_ns: hold_ns,
        distance: 100.0,
        inclusive_distance: false,
        axis: None,
        slop: TapSlop::Strict(8.0),
        max_count: 2,
    };
    let mut mouse = TapSequence::new();
    assert_eq!(mouse.down(1u8, TapDevice::Mouse, 0, [10.0, 10.0], 100 * ms, mouse_spec), None);
    assert_eq!(mouse.up(TapDevice::Mouse, 0, [10.0, 10.0], 120 * ms, true), None);
    assert_eq!(mouse.down(1u8, TapDevice::Mouse, 0, [90.0, 10.0], 300 * ms, mouse_spec), None);
    assert_eq!(mouse.up(TapDevice::Mouse, 0, [90.0, 10.0], 470 * ms, true), Some(TapHit { count: 2, first: [10.0, 10.0], down: [90.0, 10.0] }));

    let mut veto = TapSequence::new();
    assert_eq!(veto.down(1u8, TapDevice::Mouse, 0, [10.0, 10.0], 100 * ms, mouse_spec), None);
    veto.moved(TapDevice::Mouse, 0, [19.0, 10.0], 110 * ms);
    assert_eq!(veto.up(TapDevice::Mouse, 0, [10.0, 10.0], 120 * ms, true), None);
    assert_eq!(veto.down(1u8, TapDevice::Mouse, 0, [10.0, 10.0], 200 * ms, mouse_spec), None);
    assert_eq!(veto.up(TapDevice::Mouse, 0, [10.0, 10.0], 220 * ms, true), None);

    for (clock, dev) in [(TapClock::UpToDown, TapDevice::Touch), (TapClock::UpToUp, TapDevice::Mouse), (TapClock::DownToDown, TapDevice::Mouse)] {
        let spec = TapSpec { clock, max_hold_ns: hold_ns, ..touch_spec };
        let mut held = TapSequence::new();
        assert_eq!(held.down(1u8, dev, 1, [10.0, 10.0], 100 * ms, spec), None);
        assert_eq!(held.up(dev, 1, [10.0, 10.0], 100 * ms + hold_ns, true), None);
        let d2 = held.down(1u8, dev, 2, [10.0, 10.0], 100 * ms + hold_ns + 80 * ms, spec);
        let u2 = held.up(dev, 2, [10.0, 10.0], 100 * ms + hold_ns + 90 * ms, true);
        assert!(d2.is_none() && u2.is_none(), "{clock:?}: press held to hold_ns must not seed double-tap");

        let mut short = TapSequence::new();
        let down1 = 100 * ms;
        let up1 = down1 + hold_ns - 1;
        let down2 = if clock == TapClock::DownToDown { down1 + 80 * ms } else { up1 + 80 * ms };
        assert_eq!(short.down(1u8, dev, 1, [10.0, 10.0], down1, spec), None);
        assert_eq!(short.up(dev, 1, [10.0, 10.0], if clock == TapClock::DownToDown { down1 + 20 * ms } else { up1 }, true), None);
        let d2 = short.down(1u8, dev, 2, [10.0, 10.0], down2, spec);
        let u2 = short.up(dev, 2, [10.0, 10.0], down2 + 10 * ms, true);
        assert!(d2.is_some() || u2.is_some(), "{clock:?}: press under hold_ns must seed double-tap");
    }
}

#[test]
fn a_tap_on_an_axis_pairs_along_it_and_its_release_says_where_a_second_tap_counts() {
    let ms = 1_000_000u64;
    let spec = |axis| TapSpec {
        clock: TapClock::UpToDownOnRelease,
        min_gap_ns: MIN_DOUBLE_TAP_NS,
        max_gap_ns: DEFAULT_DOUBLE_TAP_NS,
        max_hold_ns: Policy::logical(1.0).hold_ns(),
        distance: 24.0,
        inclusive_distance: false,
        axis,
        slop: TapSlop::Inclusive(8.0),
        max_count: 2,
    };
    let first = [10.0, 100.0];
    let tap = |seq: &mut TapSequence<u8>, spec: TapSpec, contact: u64, pos: [f32; 2], at: u64, held: u64| {
        let _ = seq.down(1, TapDevice::Touch, contact, pos, at * ms, spec);
        let release = seq.finish_up(TapDevice::Touch, contact, pos, (at + held) * ms, true);
        seq.commit_release(release.clone(), true);
        release
    };
    for (axis, second, pairs) in [
        (None, [38.0, 100.0], false), (None, [10.0, 123.0], true),
        (Some(Axis::Vertical), [90.0, 123.0], true), (Some(Axis::Vertical), [10.0, 124.0], false),
        (Some(Axis::Horizontal), [33.0, 300.0], true), (Some(Axis::Horizontal), [34.0, 100.0], false),
    ] {
        let mut seq = TapSequence::new();
        let opened = tap(&mut seq, spec(axis), 1, first, 10, 16);
        assert_eq!((opened.hit, opened.second_tap), (None, Some(SecondTap { at: first, reach: 24.0, within_ns: DEFAULT_DOUBLE_TAP_NS })));
        let closed = tap(&mut seq, spec(axis), 2, second, 106, 16);
        assert_eq!(closed.hit.is_some(), pairs, "{axis:?} {second:?}");
        assert_eq!(closed.second_tap.is_none(), pairs, "a pair leaves nothing to wait for");
    }
    assert_eq!(tap(&mut TapSequence::new(), spec(None), 1, first, 10, 450).second_tap, None, "a held press is no first tap");
}

#[test]
fn canvas_transform_thresholds_reduction_and_scrub_priority() {
    let policy = Policy::logical(1.0);
    let ms = 1_000_000u64;

    let mut pan = Contacts::default();
    pan.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    pan.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
    assert_eq!(pan.contact(1, Phase::Move, Some([8.0, 0.0]), 20 * ms, policy, true), None);
    assert_eq!(pan.contact(2, Phase::Move, Some([208.0, 0.0]), 21 * ms, policy, true), None);
    assert!(pan.transform().is_none(), "exact 8 pt pan stays pending");
    assert_eq!(pan.contact(1, Phase::Move, Some([8.02, 0.0]), 22 * ms, policy, true), Some(Intent::Transform));
    let t = pan.transform().unwrap();
    assert!((t.from[0] - 100.0).abs() < 1e-4 && (t.to[0] - 108.01).abs() < 1e-4 && (t.scale - 199.98 / 200.0).abs() < 1e-6, "the claim carries the pan since Down: {t:?}");

    let mut zoom = Contacts::default();
    zoom.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    zoom.contact(2, Phase::Down, Some([256.0, 0.0]), 11 * ms, policy, true);
    assert_eq!(zoom.contact(2, Phase::Move, Some([272.0, 0.0]), 20 * ms, policy, true), None);
    assert!(zoom.transform().is_none(), "exact 8 pt radius/pan stays pending");
    assert_eq!(zoom.contact(2, Phase::Move, Some([272.04, 0.0]), 21 * ms, policy, true), Some(Intent::Transform));
    let tz = zoom.transform().unwrap();
    assert!((tz.scale - 136.02 / 128.0).abs() < 1e-6 && (tz.from[0] - 128.0).abs() < 1e-4 && (tz.to[0] - 136.02).abs() < 1e-4, "{tz:?}");

    let mut rot = Contacts::default();
    rot.contact(1, Phase::Down, Some([-100.0, 0.0]), 10 * ms, policy, true);
    rot.contact(2, Phase::Down, Some([100.0, 0.0]), 11 * ms, policy, true);
    let exact = 0.08_f32;
    let (s0, c0) = exact.sin_cos();
    assert_eq!(rot.contact(1, Phase::Move, Some([-100.0 * c0, -100.0 * s0]), 20 * ms, policy, true), None);
    assert_eq!(rot.contact(2, Phase::Move, Some([100.0 * c0, 100.0 * s0]), 21 * ms, policy, true), None);
    assert!(rot.transform().is_none(), "exact 8 pt arc stays pending");
    let over = 0.081_f32;
    let (s1, c1) = over.sin_cos();
    assert_eq!(rot.contact(2, Phase::Move, Some([100.0 * c1, 100.0 * s1]), 22 * ms, policy, true), Some(Intent::Transform));
    let tr = rot.transform().unwrap();
    assert!((tr.rotation - 0.0805).abs() < 1e-4 && (tr.scale - 1.0).abs() < 1e-6, "the claim carries the turn since Down: {tr:?}");

    let mut reverse = Contacts::default();
    reverse.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    reverse.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
    for (step, dx) in [6.0, 0.0, 6.0, 0.0].into_iter().enumerate() {
        assert_eq!(reverse.contact(1, Phase::Move, Some([dx, 0.0]), (20 + step as u64 * 2) * ms, policy, true), None);
        assert_eq!(reverse.contact(2, Phase::Move, Some([200.0 + dx, 0.0]), (21 + step as u64 * 2) * ms, policy, true), None);
    }
    assert!(reverse.decided().is_none());

    let mut seam = Contacts::default();
    seam.contact(1, Phase::Down, Some([100.0, 100.0]), 10 * ms, policy, true);
    seam.contact(2, Phase::Down, Some([0.0, 101.0]), 11 * ms, policy, true);
    seam.contact(1, Phase::Move, Some([120.0, 100.0]), 15 * ms, policy, true);
    seam.contact(1, Phase::Move, Some([100.0, 100.0]), 16 * ms, policy, true);
    seam.contact(2, Phase::Move, Some([0.0, 99.0]), 20 * ms, policy, true);
    let ts = seam.transform().unwrap();
    assert!(ts.rotation > 0.0 && ts.rotation < 0.1, "seam crossing stays small positive: {}", ts.rotation);

    let mut coincident = Contacts::default();
    coincident.contact(1, Phase::Down, Some([100.0, 100.0]), 10 * ms, policy, true);
    coincident.contact(2, Phase::Down, Some([100.0, 100.0]), 11 * ms, policy, true);
    assert_eq!(coincident.contact(1, Phase::Move, Some([110.0, 100.0]), 20 * ms, policy, true), None);
    assert_eq!(coincident.contact(2, Phase::Move, Some([110.0, 100.0]), 21 * ms, policy, true), Some(Intent::Transform));
    let tc = coincident.transform().unwrap();
    assert!((tc.scale - 1.0).abs() < 1e-6 && tc.rotation.abs() < 1e-6 && (tc.to[0] - tc.from[0] - 10.0).abs() < 1e-4, "{tc:?}");

    let mut small = Contacts::default();
    small.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    small.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
    for step in 1..=200u64 {
        let x = step as f32 * 0.04;
        assert_eq!(small.contact(1, Phase::Move, Some([x, 0.0]), (20 + step * 2) * ms, policy, true), None);
        assert_eq!(small.contact(2, Phase::Move, Some([200.0 + x, 0.0]), (21 + step * 2) * ms, policy, true), None);
    }
    assert!(small.decided().is_none(), "200 * 0.04 = 8.0 stays pending");
    assert_eq!(small.contact(1, Phase::Move, Some([8.04, 0.0]), 600 * ms, policy, true), Some(Intent::Transform));
    let t_small = small.transform().unwrap();
    assert!((t_small.from[0] - 100.0).abs() < 1e-3 && (t_small.to[0] - 108.02).abs() < 1e-4, "many small steps add up: {t_small:?}");

    let mut wide = Contacts::default();
    wide.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    wide.contact(2, Phase::Down, Some([1000.0, 0.0]), 11 * ms, policy, true);
    assert_eq!(wide.contact(2, Phase::Move, Some([988.0, 0.0]), 20 * ms, policy, true), None);
    assert!(wide.transform().is_none(), "12 pt on 1000 pt wide pair stays pending");
    assert_eq!(wide.contact(2, Phase::Move, Some([983.0, 0.0]), 25 * ms, policy, true), Some(Intent::Transform));
    let tw = wide.transform().unwrap();
    assert!((tw.from[0] - 500.0).abs() < 1e-4 && (tw.to[0] - 491.5).abs() < 1e-4);
    assert!((tw.scale - 491.5 / 500.0).abs() < 1e-6 && tw.rotation.abs() < 1e-6, "{tw:?}");

    let mut pending_lift = Contacts::default();
    pending_lift.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    pending_lift.contact(2, Phase::Down, Some([1000.0, 0.0]), 11 * ms, policy, true);
    pending_lift.contact(2, Phase::Move, Some([988.0, 0.0]), 20 * ms, policy, true);
    pending_lift.contact(1, Phase::Up, Some([0.0, 0.0]), 30 * ms, policy, true);
    assert_eq!(pending_lift.contact(2, Phase::Move, Some([987.0, 0.0]), 40 * ms, policy, true), None);
    assert!(pending_lift.transform().is_none(), "pending lift must not convert old drift into 1-finger drag");

    let mut pan_after_pinch = Contacts::default();
    pan_after_pinch.contact(1, Phase::Down, Some([300.0, 400.0]), 10 * ms, policy, true);
    pan_after_pinch.contact(2, Phase::Down, Some([500.0, 400.0]), 15 * ms, policy, true);
    pan_after_pinch.contact(1, Phase::Move, Some([350.0, 400.0]), 60 * ms, policy, true);
    pan_after_pinch.contact(2, Phase::Move, Some([450.0, 400.0]), 65 * ms, policy, true);
    pan_after_pinch.contact(2, Phase::Up, Some([450.0, 400.0]), 80 * ms, policy, true);
    pan_after_pinch.contact(1, Phase::Move, Some([362.0, 400.0]), 90 * ms, policy, true);
    assert!(pan_after_pinch.transform().is_some());
    pan_after_pinch.contact(1, Phase::Move, Some([420.0, 400.0]), 170 * ms, policy, true);
    assert_eq!(pan_after_pinch.contact(1, Phase::Up, Some([425.0, 400.0]), 181 * ms, policy, true), None, "a pan past 100 ms after the first lift is not a quick pinch");

    let mut scrub = Contacts::default();
    for id in 0..3u64 { scrub.contact(id, Phase::Down, Some([300.0 + 80.0 * id as f32, 400.0]), (10 + id) * ms, policy, true); }
    let mut saw_transform = false;
    let mut saw_scrub = false;
    for (step, dx) in [60.0, 0.0, 60.0].into_iter().enumerate() {
        for id in 0..3u64 {
            let intent = scrub.contact(id, Phase::Move, Some([300.0 + 80.0 * id as f32 + dx, 400.0]), (50 + step as u64 * 50 + id) * ms, policy, true);
            saw_transform |= intent == Some(Intent::Transform);
            if intent == Some(Intent::Scrub) {
                saw_scrub = true;
                assert!(scrub.transform().is_none());
            }
        }
    }
    assert!(!saw_transform && saw_scrub && scrub.decided() == Some(Intent::Scrub));
}

#[test]
fn canvas_chords_scale_tap_slop_by_peak_count_while_hold_and_transform_start_at_one_slop() {
    let ms = 1_000_000u64;
    let policy = Policy::logical(1.0);

    let mut pair_12 = Contacts::default();
    pair_12.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    pair_12.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
    assert!(pair_12.repeat_deadline().is_some());
    assert_eq!(pair_12.contact(1, Phase::Move, Some([12.0, 0.0]), 40 * ms, policy, true), None);
    assert_eq!(pair_12.repeat_deadline(), None, "12 pt cancels 1*s hold stillness");
    assert!(pair_12.transform().is_none());
    pair_12.contact(1, Phase::Up, Some([12.0, 0.0]), 120 * ms, policy, true);
    assert_eq!(pair_12.contact(2, Phase::Up, Some([200.0, 0.0]), 130 * ms, policy, true), Some(Intent::Tap(2)));

    for n in 2..=4usize {
        let limit = n as f32 * policy.slop;
        for (disp, expect) in [(limit - 0.1, true), (limit, false), (limit + 0.1, false)] {
            let mut c = Contacts::default();
            for id in 0..n as u64 {
                c.contact(id, Phase::Down, Some([300.0 * id as f32, 0.0]), (10 + id) * ms, policy, true);
            }
            let mut result = None;
            for id in 0..n as u64 {
                let x = 300.0 * id as f32 + if id == 0 { disp } else { 0.0 };
                result = result.or(c.contact(id, Phase::Up, Some([x, 0.0]), (80 + id) * ms, policy, true));
            }
            assert_eq!(result, expect.then_some(Intent::Tap(n as u8)), "n={n} disp={disp}");
        }
    }

    let mut out_and_back = Contacts::default();
    out_and_back.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    out_and_back.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
    assert_eq!(out_and_back.contact(1, Phase::Move, Some([16.0, 0.0]), 30 * ms, policy, true), None);
    assert_eq!(out_and_back.contact(1, Phase::Move, Some([0.0, 0.0]), 50 * ms, policy, true), None);
    out_and_back.contact(1, Phase::Up, Some([0.0, 0.0]), 70 * ms, policy, true);
    assert_eq!(out_and_back.contact(2, Phase::Up, Some([200.0, 0.0]), 80 * ms, policy, true), None, "crossing 2*s is sticky even on return");

    for (disp, expect) in [(20.0, Some(Intent::Tap(3))), (24.0, None)] {
        let mut peak_after_lift = Contacts::default();
        for id in 0..3u64 {
            peak_after_lift.contact(id, Phase::Down, Some([300.0 * id as f32, 0.0]), (10 + id) * ms, policy, true);
        }
        peak_after_lift.contact(0, Phase::Up, Some([0.0, 0.0]), 40 * ms, policy, true);
        peak_after_lift.contact(1, Phase::Up, Some([300.0 + disp, 0.0]), 50 * ms, policy, true);
        assert_eq!(peak_after_lift.contact(2, Phase::Up, Some([600.0, 0.0]), 60 * ms, policy, true), expect, "peak after lift disp={disp}");
    }

    for (early, expect) in [(9.0, Some(Intent::Tap(2))), (15.9, Some(Intent::Tap(2))), (16.0, None)] {
        let mut c = Contacts::default();
        c.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
        let _ = c.contact(1, Phase::Move, Some([early, 0.0]), 20 * ms, policy, true);
        c.contact(2, Phase::Down, Some([200.0, 0.0]), 30 * ms, policy, true);
        c.contact(1, Phase::Up, Some([early, 0.0]), 40 * ms, policy, true);
        assert_eq!(c.contact(2, Phase::Up, Some([200.0, 0.0]), 50 * ms, policy, true), expect, "first finger drifts {early} before the second lands");
    }

    let custom = Policy { hold_ms: 400, double_tap_ms: 300, slop: 10.0 };
    for (disp, expect) in [(19.9, Some(Intent::Tap(2))), (20.0, None)] {
        let mut c = Contacts::default();
        c.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, custom, true);
        c.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, custom, true);
        c.contact(1, Phase::Up, Some([disp, 0.0]), 50 * ms, custom, true);
        assert_eq!(c.contact(2, Phase::Up, Some([200.0, 0.0]), 60 * ms, custom, true), expect, "custom slop disp={disp}");
    }

    for (end_ms, expect) in [(510, Some(Intent::Tap(2))), (511, None)] {
        let mut c = Contacts::default();
        c.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
        c.contact(2, Phase::Down, Some([200.0, 0.0]), 11 * ms, policy, true);
        c.contact(1, Phase::Up, Some([12.0, 0.0]), (end_ms - 1) * ms, policy, true);
        assert_eq!(c.contact(2, Phase::Up, Some([200.0, 0.0]), end_ms * ms, policy, true), expect, "chord window end={end_ms}");
    }

    let mut swapped = Contacts::default();
    swapped.contact(1, Phase::Down, Some([0.0, 0.0]), 10 * ms, policy, true);
    swapped.contact(2, Phase::Down, Some([17.0, 0.0]), 11 * ms, policy, true);
    swapped.contact(1, Phase::Up, Some([17.0, 0.0]), 40 * ms, policy, true);
    assert_eq!(swapped.contact(2, Phase::Up, Some([0.0, 0.0]), 50 * ms, policy, true), None, "swapped IDs must not pair");

    let mut five = Contacts::default();
    for id in 0..5u64 { five.contact(id, Phase::Down, Some([100.0 * id as f32, 0.0]), (10 + id) * ms, policy, true); }
    for id in 0..4u64 { five.contact(id, Phase::Up, Some([100.0 * id as f32, 0.0]), (50 + id) * ms, policy, true); }
    assert_eq!(five.contact(4, Phase::Up, Some([400.0, 0.0]), 60 * ms, policy, true), None, "fifth finger disables tap");

    let mut zero_time = Contacts::default();
    zero_time.contact(1, Phase::Down, Some([0.0, 0.0]), 0, policy, true);
    zero_time.contact(2, Phase::Down, Some([200.0, 0.0]), 0, policy, true);
    zero_time.contact(1, Phase::Up, Some([0.0, 0.0]), 0, policy, true);
    assert_eq!(zero_time.contact(2, Phase::Up, Some([200.0, 0.0]), 0, policy, true), None, "zero time disables tap");

    let mut rev_id = Contacts::default();
    rev_id.contact(1, Phase::Down, Some([0.0, 0.0]), 20 * ms, policy, true);
    rev_id.contact(2, Phase::Down, Some([200.0, 0.0]), 15 * ms, policy, true);
    rev_id.contact(1, Phase::Up, Some([0.0, 0.0]), 19 * ms, policy, true);
    assert_eq!(rev_id.contact(2, Phase::Up, Some([200.0, 0.0]), 30 * ms, policy, true), None, "reversed time on same ID cancels tap");

    let mut interleaved = Contacts::default();
    interleaved.contact(1, Phase::Down, Some([0.0, 0.0]), 20 * ms, policy, true);
    interleaved.contact(2, Phase::Down, Some([200.0, 0.0]), 15 * ms, policy, true);
    interleaved.contact(1, Phase::Up, Some([10.0, 0.0]), 40 * ms, policy, true);
    assert_eq!(interleaved.contact(2, Phase::Up, Some([200.0, 0.0]), 35 * ms, policy, true), Some(Intent::Tap(2)), "interleaved timestamps across IDs stay valid");

    let mut drifting_quad = Contacts::default();
    for id in 0..4u64 { drifting_quad.contact(id, Phase::Down, Some([100.0 * id as f32, 0.0]), (10 + id) * ms, policy, true); }
    let mut claimed = false;
    for id in 0..4u64 {
        claimed |= drifting_quad.contact(id, Phase::Move, Some([100.0 * id as f32 + 9.0, 0.0]), (30 + id) * ms, policy, true) == Some(Intent::Transform);
    }
    assert!(!claimed, "4 fingers drifting 9 pt must not claim transform");
    let mut tap = None;
    for id in 0..4u64 { tap = tap.or(drifting_quad.contact(id, Phase::Up, Some([100.0 * id as f32 + 9.0, 0.0]), (60 + id) * ms, policy, true)); }
    assert_eq!(tap, Some(Intent::Tap(4)), "four-finger drift inside the tap allowance is still a tap");
}

#[test]
fn three_finger_scrub_limits_sideways_drift_by_slop_and_travel_and_fails_stickily() {
    let ms = 1_000_000u64;
    let policy = Policy::logical(1.0);
    let run = |slop: f32, leg: f32, dy: f32, end_ms: u64| {
        let p = Policy { hold_ms: 400, double_tap_ms: 300, slop };
        let mut c = Contacts::default();
        for id in 0..3u64 {
            c.contact(id, Phase::Down, Some([300.0 + 80.0 * id as f32, 400.0]), (10 + id) * ms, p, true);
        }
        let mut saw_scrub = false;
        let mut step_all = |c: &mut Contacts, dx: f32, t_ms: u64| {
            for id in 0..3u64 {
                let intent = c.contact(id, Phase::Move, Some([300.0 + 80.0 * id as f32 + dx, 400.0]), (t_ms + id) * ms, p, true);
                if intent == Some(Intent::Scrub) {
                    saw_scrub = true;
                    assert!(c.transform().is_none());
                }
            }
        };
        step_all(&mut c, leg, 100);
        c.contact(0, Phase::Move, Some([300.0 + leg * 0.5, 400.0 + dy]), 200 * ms, p, true);
        step_all(&mut c, 0.0, 300);
        step_all(&mut c, leg, end_ms);
        (saw_scrub, c.decided())
    };

    assert_eq!(run(8.0, 48.0, 20.0, 400), (true, Some(Intent::Scrub)), "20 pt transverse inside 3*s must clear");
    assert_eq!(run(8.0, 48.0, 24.0, 400), (true, Some(Intent::Scrub)), "exact 24 pt = 3*s transverse must clear");
    assert_eq!(run(8.0, 48.0, 24.05, 400), (false, None), "24+eps transverse fails stickily without becoming a transform");
    assert!(run(8.0, 120.0, 60.0, 400).0, "half of a 120 pt leg may drift sideways");
    assert!(!run(8.0, 120.0, 60.1, 400).0, "past half of the leg fails stickily");
    assert!(!run(8.0, 15.0, 0.0, 400).0, "15 pt < 2*s leg must not clear");
    assert_eq!(run(8.0, 16.0, 0.0, 400), (true, Some(Intent::Scrub)), "exact 16 pt = 2*s leg must clear");
    assert_eq!(run(12.0, 60.0, 36.0, 400), (true, Some(Intent::Scrub)), "scaled 3*12 = 36 pt transverse must clear");
    assert!(!run(12.0, 60.0, 36.1, 400).0, "scaled 36.1 > 3*12 transverse must fail stickily");
    assert_eq!(run(8.0, 48.0, 20.0, 2008), (true, Some(Intent::Scrub)), "within 2 s window clears");
    assert!(!run(8.0, 48.0, 20.0, 2011).0, "past 2 s window rejects");

    let mut active_pair = Contacts::default();
    active_pair.contact(0, Phase::Down, Some([300.0, 400.0]), 10 * ms, policy, true);
    active_pair.contact(1, Phase::Down, Some([380.0, 400.0]), 11 * ms, policy, true);
    active_pair.contact(0, Phase::Move, Some([330.0, 400.0]), 40 * ms, policy, true);
    active_pair.contact(1, Phase::Move, Some([410.0, 400.0]), 41 * ms, policy, true);
    assert_eq!(active_pair.decided(), Some(Intent::Transform));
    active_pair.contact(2, Phase::Down, Some([460.0, 400.0]), 300 * ms, policy, true);
    let mut joined_scrub = false;
    for (step, dx) in [60.0, 0.0, 60.0].into_iter().enumerate() {
        for id in 0..3u64 {
            let base_x = if id < 2 { 330.0 + 80.0 * id as f32 } else { 460.0 };
            joined_scrub |= active_pair.contact(id, Phase::Move, Some([base_x + dx, 400.0]), (340 + step as u64 * 100 + id) * ms, policy, true) == Some(Intent::Scrub);
        }
    }
    assert!(!joined_scrub, "late third finger joining committed pair transform must never scrub");
}

#[test]
fn a_fast_pinch_quick_pinches_while_the_last_finger_keeps_moving_after_the_first_lift() {
    let policy = Policy::logical(1.);
    let mut results = Vec::new();
    for stagger_ms in [0u64, 8, 16, 24, 40, 56, 72, 90] {
        let mut contacts = Contacts::default();
        let ms = |t: u64| 1_000_000_000 + t * 1_000_000;
        let mut xs = [300f32, 700.];
        contacts.contact(1, Phase::Down, Some([xs[0], 400.]), ms(0), policy, true);
        contacts.contact(2, Phase::Down, Some([xs[1], 400.]), ms(12), policy, true);
        let mut t = 20;
        for _ in 0..12 {
            xs[0] += 10.;
            xs[1] -= 10.;
            contacts.contact(1, Phase::Move, Some([xs[0], 400.]), ms(t), policy, true);
            contacts.contact(2, Phase::Move, Some([xs[1], 400.]), ms(t + 4), policy, true);
            t += 8;
        }
        contacts.contact(1, Phase::Up, Some([xs[0], 400.]), ms(t), policy, true);
        let lift = t;
        while t + 8 <= lift + stagger_ms {
            t += 8;
            xs[1] -= 10.;
            contacts.contact(2, Phase::Move, Some([xs[1], 400.]), ms(t), policy, true);
        }
        let last = contacts.contact(2, Phase::Up, Some([xs[1], 400.]), ms(lift + stagger_ms), policy, true);
        results.push((stagger_ms, last));
    }
    assert!(results.iter().all(|(_, intent)| *intent == Some(Intent::QuickPinch { outward: false })), "{results:?}");
}

#[test]
fn up_to_down_on_release_confirms_clean_lift_and_yields_to_drag_or_hold() {
    let ms = 1_000_000u64;
    let spec = TapSpec {
        clock: TapClock::UpToDownOnRelease,
        min_gap_ns: MIN_DOUBLE_TAP_NS,
        max_gap_ns: DEFAULT_DOUBLE_TAP_NS,
        max_hold_ns: DEFAULT_HOLD_MS as u64 * ms,
        distance: 24.0,
        inclusive_distance: false,
        axis: None,
        slop: TapSlop::Inclusive(DEFAULT_SLOP),
        max_count: 2,
    };
    for device in [TapDevice::Touch, TapDevice::Pen] {
        let mut seq = TapSequence::new();
        assert!(seq.down(1u64, device, 1, [10.0, 10.0], 100 * ms, spec).is_none());
        assert!(seq.up(device, 1, [10.0, 10.0], 120 * ms, true).is_none());
        assert!(seq.down(1u64, device, 2, [12.0, 10.0], 180 * ms, spec).is_none());
        assert_eq!(seq.up(device, 2, [12.0, 10.0], 200 * ms, true).map(|h| h.count), Some(2));

        let mut dragged = TapSequence::new();
        dragged.down(1u64, device, 1, [10.0, 10.0], 100 * ms, spec);
        dragged.up(device, 1, [10.0, 10.0], 120 * ms, true);
        assert!(dragged.down(1u64, device, 2, [10.0, 10.0], 180 * ms, spec).is_none());
        dragged.moved(device, 2, [40.0, 10.0], 195 * ms);
        assert!(dragged.up(device, 2, [40.0, 10.0], 210 * ms, true).is_none());

        let mut held = TapSequence::new();
        held.down(1u64, device, 1, [10.0, 10.0], 100 * ms, spec);
        held.up(device, 1, [10.0, 10.0], 120 * ms, true);
        assert!(held.down(1u64, device, 2, [10.0, 10.0], 180 * ms, spec).is_none());
        assert!(held.up(device, 2, [10.0, 10.0], 600 * ms, true).is_none());

        let mut cleared = TapSequence::new();
        assert!(cleared.down(1u64, device, 1, [10.0, 10.0], 100 * ms, spec).is_none());
        assert!(cleared.up(device, 1, [10.0, 10.0], 120 * ms, true).is_none());
        assert!(cleared.down(1u64, device, 2, [10.0, 10.0], 180 * ms, spec).is_none());
        cleared.clear_seed();
        assert!(cleared.seed_key().is_none());
        assert_eq!(cleared.up(device, 2, [10.0, 10.0], 200 * ms, true), None);
    }
}

fn play(fingers: usize, end_ms: u64, slop: f32, path: impl Fn(usize, f32) -> [f32; 2]) -> Vec<Intent> {
    let policy = Policy { slop, ..Policy::logical(1.0) };
    let mut c = Contacts::default();
    let mut intents = Vec::new();
    for ms in (0..=end_ms).step_by(8) {
        for i in 0..fingers {
            let land = 12 * i as u64;
            if ms < land / 8 * 8 { continue; }
            let phase = if ms == land / 8 * 8 { Phase::Down } else { Phase::Move };
            intents.extend(c.contact(i as u64, phase, Some(path(i, ms as f32 / end_ms as f32)), (1_000 + ms) * 1_000_000 + i as u64, policy, true));
        }
    }
    for i in 0..fingers {
        intents.extend(c.contact(i as u64, Phase::Up, Some(path(i, 1.0)), (1_001 + end_ms) * 1_000_000 + i as u64, policy, true));
    }
    intents
}

#[test]
fn a_multi_finger_tap_survives_whole_hand_drift_up_to_its_allowance_in_every_direction() {
    type Path<'a> = Box<dyn Fn(usize, f32) -> [f32; 2] + 'a>;
    for slop in [8.0, 24.0] {
        for fingers in 2..=4 {
            let home = |i: usize| [slop * 25.0 * i as f32, slop * 3.0 * (i % 2) as f32];
            let middle = home(fingers - 1)[0] / 2.0;
            for (share, taps) in [(0.6, true), (0.97, true), (1.03, false)] {
                let drift = share * slop * fingers as f32;
                let mut hands: Vec<(String, Path<'_>)> = Vec::new();
                for degrees in (0..360).step_by(30) {
                    let (sin, cos) = (degrees as f32).to_radians().sin_cos();
                    hands.push((format!("together {degrees}°"), Box::new(move |i, u| [home(i)[0] + drift * u * cos, home(i)[1] + drift * u * sin])));
                }
                for (name, way) in [("apart", 1.0), ("closer", -1.0)] {
                    hands.push((name.into(), Box::new(move |i, u| [home(i)[0] + way * drift * u * (home(i)[0] - middle).signum(), home(i)[1]])));
                }
                hands.push(("twist".into(), Box::new(move |i, u| [home(i)[0], home(i)[1] + drift * u * (home(i)[0] - middle).signum()])));
                for (name, path) in hands {
                    let intents = play(fingers, 160, slop, path);
                    let tapped = intents.last() == Some(&Intent::Tap(fingers as u8));
                    assert_eq!(tapped, taps, "{fingers} fingers {name}, {share} of the allowance, slop {slop}: {intents:?}");
                    if fingers == 2 {
                        assert!(intents.contains(&Intent::Transform) || share < 0.97, "2 fingers {name}: navigation keeps starting at one slop");
                    } else {
                        assert!(!intents.contains(&Intent::Transform), "{fingers} fingers {name}: three or four fingers never navigate");
                    }
                }
            }
        }
    }
}

#[test]
fn a_hand_scrubs_along_its_natural_curve_with_three_or_four_fingers() {
    let home = |i: usize| [300.0 + 75.0 * i as f32, 400.0 - 20.0 * (i % 2) as f32];
    let sweep = |u: f32, strokes: f32| 0.5 - 0.5 * (u * strokes * std::f32::consts::PI).cos();
    let scrubs = |intents: Vec<Intent>| intents.iter().filter(|&&intent| intent == Intent::Scrub).count();
    for slop in [8.0, 24.0] {
        let size = slop / 8.0;
        for fingers in 3..=4 {
            let middle = 300.0 + 37.5 * (fingers - 1) as f32;
            let swing = |radius: f32, travel: f32, slide: f32, strokes: f32| move |i: usize, u: f32| {
                let angle = (slide * u.min(0.05) / 0.05 + travel * sweep(u, strokes)) / radius;
                let (x, y) = (home(i)[0] - middle, home(i)[1] - 400.0 - radius);
                [size * (middle + x * angle.cos() - y * angle.sin()), size * (400.0 + radius + x * angle.sin() + y * angle.cos())]
            };
            for radius in [350.0, 500.0, 900.0, 5000.0] {
                for travel in [40.0, 80.0, 120.0] {
                    assert_eq!(scrubs(play(fingers, 640, slop, swing(radius, travel, 0.0, 4.0))), 1, "{fingers} fingers, {travel} px about a joint {radius} px away, slop {slop}");
                }
            }
            assert_eq!(scrubs(play(fingers, 640, slop, swing(500.0, 120.0, 14.0, 4.0))), 1, "{fingers} fingers already sliding as they land");
            assert_eq!(scrubs(play(fingers, 640, slop, swing(500.0, 120.0, 0.0, 2.0))), 0, "one stroke and back is a pan");
            for radius in [40.0, 100.0, 180.0] {
                let circle = |i: usize, u: f32| { let a = u * 3.0 * std::f32::consts::TAU; [size * (home(i)[0] + radius * (a.cos() - 1.0)), size * (home(i)[1] + radius * a.sin())] };
                assert_eq!(scrubs(play(fingers, 1_500, slop, circle)), 0, "{fingers} fingers circling at {radius} px");
            }
            let pinch = |i: usize, u: f32| [size * (middle + (home(i)[0] - middle) * (1.0 - 0.6 * sweep(u, 6.0))), size * home(i)[1]];
            assert_eq!(scrubs(play(fingers, 1_200, slop, pinch)), 0, "{fingers} fingers pinching in and out");
        }
    }
}

fn perform(contacts: &mut Contacts, slop: f32, events: &[(u64, u64, Phase, [f32; 2])]) -> Vec<(u64, Intent)> {
    let policy = Policy { slop, ..Policy::logical(1.0) };
    let mut events = events.to_vec();
    events.sort_by_key(|event| event.0);
    events.into_iter().filter_map(|(ms, id, phase, pos)| Some((ms, contacts.contact(id, phase, Some(pos), (1_000 + ms) * 1_000_000, policy, true)?))).collect()
}

#[test]
fn quick_repeated_taps_each_count_when_the_next_lands_before_the_last_finger_lifts() {
    let home = |finger: u64| [300.0 + 200.0 * finger as f32, 400.0 - 20.0 * (finger % 2) as f32];
    for fingers in 2..=4u64 {
        for overlap in [0, 5, 15, 30, 45] {
            for lift_gap in [6, 14] {
                for first_lifts_last in [false, true] {
                    for (reuse_ids, drift) in [(false, 0.0), (true, 0.0), (false, 12.0), (true, 12.0)] {
                        let (mut c, mut events) = (Contacts::default(), Vec::new());
                        let lifted = 70 + lift_gap * (fingers - 1);
                        for tap in 0..5 {
                            let start = tap * (lifted - overlap.min(lift_gap * (fingers - 1)));
                            for finger in 0..fingers {
                                let slot = if reuse_ids { finger + fingers * (tap % 2) } else { finger + fingers * tap };
                                let order = if first_lifts_last { fingers - 1 - finger } else { finger };
                                let end = [home(finger)[0] + drift, home(finger)[1]];
                                events.push((start + finger, slot, Phase::Down, home(finger)));
                                events.push((start + 40 + finger, slot, Phase::Move, end));
                                events.push((start + 70 + lift_gap * order, slot, Phase::Up, end));
                            }
                        }
                        let taps = perform(&mut c, 8.0, &events).into_iter().filter(|(_, intent)| *intent == Intent::Tap(fingers as u8)).count();
                        assert_eq!(taps, 5, "{fingers} fingers, {overlap} ms overlap, {lift_gap} ms between lifts, first lifts last {first_lifts_last}, reused ids {reuse_ids}, drift {drift}");
                        assert!(!c.active());
                    }
                }
            }
        }
    }
}

#[test]
fn a_finger_replaced_during_a_tap_only_counts_the_tap_once_every_old_finger_lifts_in_place_and_in_time() {
    let (a, b, c, d) = ([300.0, 400.0], [500.0, 400.0], [310.0, 410.0], [505.0, 395.0]);
    let run = |events: &[(u64, u64, Phase, [f32; 2])]| perform(&mut Contacts::default(), 8.0, events).into_iter().map(|(_, intent)| intent).collect::<Vec<_>>();
    use Phase::{Cancel, Down, Move, Up};
    let begin = [(0, 1, Down, a), (8, 2, Down, b), (60, 1, Up, a), (70, 3, Down, c)];
    let with = |rest: &[(u64, u64, Phase, [f32; 2])]| run(&[&begin[..], rest].concat());

    assert_eq!(with(&[(90, 2, Up, b), (100, 3, Up, c)]), [Intent::Tap(2), Intent::Tap(1)]);
    assert_eq!(with(&[(600, 2, Up, b), (610, 3, Up, c)]), [], "an old finger that stays past the chord window is not a tap");
    assert_eq!(with(&[(90, 2, Move, [500.0, 430.0]), (100, 2, Up, [500.0, 430.0]), (110, 3, Up, c)]), [Intent::Transform], "an old finger that travels past its allowance is not a tap");
    assert_eq!(with(&[(80, 3, Move, [330.0, 410.0]), (90, 2, Up, b), (100, 3, Up, [330.0, 410.0])]), [Intent::Transform], "a new finger that already drags is not a tap's successor");
    assert_eq!(with(&[(90, 3, Up, c), (100, 2, Up, b)]), [], "a new finger that lifts first makes neither a tap");
    assert_eq!(with(&[(90, 2, Cancel, b), (100, 3, Up, c)]), [], "a cancelled old finger ends its tap");
    assert_eq!(with(&[(80, 4, Down, d), (90, 5, Down, a), (100, 2, Up, b)]), [Intent::Tap(2)], "a further finger belongs to the next tap");

    let mut pan = Contacts::default();
    let moved = [(150, 2, Move, [500.0, 440.0]), (151, 3, Move, [310.0, 450.0]), (170, 2, Move, [500.0, 480.0])];
    assert_eq!(perform(&mut pan, 8.0, &[&begin[..], &moved[..]].concat()).into_iter().map(|(_, intent)| intent).collect::<Vec<_>>(), [Intent::Transform]);
    assert!(pan.transform().is_some(), "a finger lifted and put back keeps moving the canvas");

    let mut held = Contacts::default();
    perform(&mut held, 8.0, &begin);
    assert_eq!(held.repeat_deadline(), None, "no hold repeats while the old finger may still finish its tap");
    perform(&mut held, 8.0, &[(80, 4, Down, d), (95, 2, Up, b)]);
    assert_eq!(held.repeat_deadline(), Some(1_480_000_000), "two new fingers left holding repeat as usual");
    assert_eq!(held.repeat_fingers(), 2);
}

#[test]
fn scale_quick_pinch_shares_time_scale_turn_drift_reversal_and_cancel_rules() {
    let ms = 1_000_000u64;
    let run = |steps: &[(f32, [f32; 2], f32, u64)], end_ms: u64, cancelled: bool| {
        let mut p = ScaleQuickPinch::new(100 * ms);
        for &(scale, delta, rot, t_ms) in steps {
            p.update(scale, delta, rot, (100 + t_ms) * ms);
        }
        p.finish((100 + end_ms) * ms, cancelled, DEFAULT_SLOP)
    };

    assert_eq!(run(&[(0.74, [0., 0.], 0., 280)], 300, false), Some(false));
    assert_eq!(run(&[(0.75, [0., 0.], 0., 120)], 140, false), None);
    assert_eq!(run(&[(0.60, [0., 0.], 0., 301)], 301, false), None);
    assert_eq!(run(&[(1.34, [0., 0.], 0., 280)], 300, false), Some(true));
    assert_eq!(run(&[(1.33, [0., 0.], 0., 120)], 140, false), None);
    assert_eq!(run(&[(1.50, [0., 0.], 0., 250)], 301, false), None);
    assert_eq!(run(&[(0.60, [0., 0.], 0., 100)], 200, false), Some(false));
    assert_eq!(run(&[(0.60, [0., 0.], 0., 100)], 201, false), None);
    assert_eq!(run(&[(0.60, [0., 0.], 0., 100)], 120, true), None);
    assert_eq!(run(&[(1.01, [0., 0.], 0., 30), (0.62, [0., 0.], 0., 90), (0.63, [0., 0.], 0., 110)], 120, false), Some(false));
    assert_eq!(run(&[(1.10, [0., 0.], 0., 30), (0.65, [0., 0.], 0., 90)], 110, false), None);
    assert_eq!(run(&[(0.55, [0., 0.], 0., 60), (0.70, [0., 0.], 0., 100)], 120, false), None);
    assert_eq!(run(&[(0.90, [0., 0.], 0., 30), (1.45, [0., 0.], 0., 90)], 110, false), None);
    assert_eq!(run(&[(0.60, [0., 0.], 0.45, 80)], 100, false), Some(false));
    assert_eq!(run(&[(0.60, [0., 0.], 0.50, 80)], 100, false), None);
    assert_eq!(run(&[(0.60, [24., 0.], 0., 80)], 100, false), Some(false));
    assert_eq!(run(&[(0.60, [25., 0.], 0., 80)], 100, false), None);
    assert_eq!(run(&[(0.60, [0., 0.], 0., 100), (0.55, [0., 0.], 0., 90)], 120, false), None);
    assert_eq!(run(&[], 50, false), None);
}

#[test]
fn finger_count_motion_landing_and_lift_order_table() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Motion { Still, Pan, Pinch, Rotate, Scrub, FailedScrub }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Landing { Together, Staggered30ms, ThirdAt120ms, ThirdAt300ms }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum LiftOrder { OldestFirst, NewestFirst }

    let ms = 1_000_000u64;
    let base_ns = 1_000 * ms;
    let policy = Policy::logical(1.0);
    let home = |i: usize| [300.0 + 100.0 * i as f32, 400.0];

    for fingers in 1..=5usize {
        for motion in [Motion::Still, Motion::Pan, Motion::Pinch, Motion::Rotate, Motion::Scrub, Motion::FailedScrub] {
            let landings: &[Landing] = if fingers >= 3 {
                &[Landing::Together, Landing::Staggered30ms, Landing::ThirdAt120ms, Landing::ThirdAt300ms]
            } else {
                &[Landing::Together, Landing::Staggered30ms]
            };
            for &landing in landings {
                for lift_order in [LiftOrder::OldestFirst, LiftOrder::NewestFirst] {
                    let case = format!("fingers={fingers} motion={motion:?} landing={landing:?} lift={lift_order:?}");
                    let mut c = Contacts::default();
                    let mut pos: Vec<[f32; 2]> = (0..fingers).map(home).collect();
                    let mut intents = Vec::new();
                    let mut motion_before_join = false;
                    let mut motion_after_join = false;
                    let mut ignored_finger_moved_view = false;
                    let mut motion_after_lift = false;
                    let mut suspends_after_first_lift = false;

                    let send = |c: &mut Contacts, intents: &mut Vec<Intent>, id: usize, phase: Phase, p: [f32; 2], t_ms: u64| {
                        if let Some(intent) = c.contact(id as u64 + 1, phase, Some(p), base_ns + t_ms * ms, policy, true) {
                            intents.push(intent);
                        }
                        c.transform().is_some()
                    };

                    let mut t_ms = 0u64;
                    match landing {
                        Landing::Together => {
                            for (i, &p) in pos.iter().enumerate() {
                                send(&mut c, &mut intents, i, Phase::Down, p, t_ms);
                            }
                        }
                        Landing::Staggered30ms => {
                            for (i, &p) in pos.iter().enumerate() {
                                t_ms = i as u64 * 30;
                                send(&mut c, &mut intents, i, Phase::Down, p, t_ms);
                            }
                        }
                        Landing::ThirdAt120ms | Landing::ThirdAt300ms => {
                            send(&mut c, &mut intents, 0, Phase::Down, pos[0], 0);
                            send(&mut c, &mut intents, 1, Phase::Down, pos[1], 20);
                            if motion != Motion::Still {
                                for step in 1..=4u64 {
                                    let f = step as f32 / 4.0;
                                    match motion {
                                        Motion::Pan | Motion::Scrub | Motion::FailedScrub => {
                                            pos[0] = [home(0)[0] + 80.0 * f, home(0)[1]];
                                            pos[1] = [home(1)[0] + 80.0 * f, home(1)[1]];
                                        }
                                        Motion::Pinch => {
                                            pos[0] = [home(0)[0] - 40.0 * f, home(0)[1]];
                                            pos[1] = [home(1)[0] + 40.0 * f, home(1)[1]];
                                        }
                                        Motion::Rotate => {
                                            pos[0] = [home(0)[0], home(0)[1] - 40.0 * f];
                                            pos[1] = [home(1)[0], home(1)[1] + 40.0 * f];
                                        }
                                        Motion::Still => {}
                                    }
                                    t_ms = 20 + step * 20;
                                    motion_before_join |= send(&mut c, &mut intents, 0, Phase::Move, pos[0], t_ms);
                                    motion_before_join |= send(&mut c, &mut intents, 1, Phase::Move, pos[1], t_ms + 2);
                                }
                            }
                            let join_ms = if landing == Landing::ThirdAt120ms { 120 } else { 300 };
                            for (i, &p) in pos.iter().enumerate().skip(2) {
                                t_ms = join_ms + (i as u64 - 2) * 10;
                                send(&mut c, &mut intents, i, Phase::Down, p, t_ms);
                            }
                        }
                    }

                    let suspends_after_join = c.suspends_navigation();
                    let armed = pos.clone();
                    let delta_at = |i: usize, dx: f32, dy: f32| [armed[i][0] + dx, armed[i][1] + dy];

                    match motion {
                        Motion::Still => {}
                        Motion::Pan => {
                            if fingers >= 3 {
                                t_ms += 20;
                                pos[2] = delta_at(2, 0.0, 25.0);
                                ignored_finger_moved_view |= send(&mut c, &mut intents, 2, Phase::Move, pos[2], t_ms);
                            }
                            t_ms += 20;
                            for (i, p) in pos.iter_mut().enumerate() {
                                *p = [p[0] + 40.0, p[1]];
                                motion_after_join |= send(&mut c, &mut intents, i, Phase::Move, *p, t_ms);
                            }
                        }
                        Motion::Pinch => {
                            if fingers >= 3 {
                                t_ms += 20;
                                pos[2] = delta_at(2, 0.0, 25.0);
                                ignored_finger_moved_view |= send(&mut c, &mut intents, 2, Phase::Move, pos[2], t_ms);
                            }
                            t_ms += 20;
                            pos[0] = [pos[0][0] - 30.0, pos[0][1]];
                            motion_after_join |= send(&mut c, &mut intents, 0, Phase::Move, pos[0], t_ms);
                            if fingers >= 2 {
                                pos[1] = [pos[1][0] + 30.0, pos[1][1]];
                                motion_after_join |= send(&mut c, &mut intents, 1, Phase::Move, pos[1], t_ms + 2);
                            }
                            for (i, p) in pos.iter_mut().enumerate().skip(2) {
                                *p = [p[0] + 30.0, p[1]];
                                motion_after_join |= send(&mut c, &mut intents, i, Phase::Move, *p, t_ms + 4);
                            }
                        }
                        Motion::Rotate => {
                            if fingers >= 3 {
                                t_ms += 20;
                                pos[2] = delta_at(2, 25.0, 0.0);
                                ignored_finger_moved_view |= send(&mut c, &mut intents, 2, Phase::Move, pos[2], t_ms);
                            }
                            t_ms += 20;
                            pos[0] = [pos[0][0], pos[0][1] - 30.0];
                            motion_after_join |= send(&mut c, &mut intents, 0, Phase::Move, pos[0], t_ms);
                            if fingers >= 2 {
                                pos[1] = [pos[1][0], pos[1][1] + 30.0];
                                motion_after_join |= send(&mut c, &mut intents, 1, Phase::Move, pos[1], t_ms + 2);
                            }
                            for (i, p) in pos.iter_mut().enumerate().skip(2) {
                                *p = [p[0], p[1] + 30.0];
                                motion_after_join |= send(&mut c, &mut intents, i, Phase::Move, *p, t_ms + 4);
                            }
                        }
                        Motion::Scrub | Motion::FailedScrub => {
                            let legs: &[(f32, f32)] = &[(-40.0, 0.0), (0.0, 0.0), (-40.0, 0.0)];
                            for (step, &(dx, _)) in legs.iter().enumerate() {
                                t_ms += 40;
                                for (i, p) in pos.iter_mut().enumerate() {
                                    *p = delta_at(i, dx, 0.0);
                                    motion_after_join |= send(&mut c, &mut intents, i, Phase::Move, *p, t_ms + i as u64);
                                }
                                if step == 0 && motion == Motion::FailedScrub {
                                    t_ms += 10;
                                    pos[0] = delta_at(0, -20.0, 60.0);
                                    motion_after_join |= send(&mut c, &mut intents, 0, Phase::Move, pos[0], t_ms);
                                }
                            }
                        }
                    }

                    let mut alive: Vec<usize> = (0..fingers).collect();
                    let order: Vec<usize> = match lift_order {
                        LiftOrder::OldestFirst => (0..fingers).collect(),
                        LiftOrder::NewestFirst => (0..fingers).rev().collect(),
                    };
                    t_ms = if motion == Motion::Still { t_ms + 40 } else { t_ms.max(460) + 20 };
                    for (step, id) in order.into_iter().enumerate() {
                        t_ms += 10;
                        send(&mut c, &mut intents, id, Phase::Up, pos[id], t_ms);
                        alive.retain(|&other| other != id);
                        if step == 0 && !alive.is_empty() {
                            suspends_after_first_lift = c.suspends_navigation();
                        }
                        if motion != Motion::Still && !alive.is_empty() {
                            t_ms += 10;
                            for &rem in &alive {
                                pos[rem][0] += 25.0;
                                motion_after_lift |= send(&mut c, &mut intents, rem, Phase::Move, pos[rem], t_ms);
                            }
                        }
                    }
                    assert!(!c.active() && !c.suspends_navigation(), "{case}: released chord must be idle");

                    let pair_kept_canvas = fingers >= 3 && match landing {
                        Landing::Together | Landing::Staggered30ms => false,
                        Landing::ThirdAt120ms => matches!(motion, Motion::Pinch | Motion::Rotate),
                        Landing::ThirdAt300ms => motion != Motion::Still,
                    };
                    let three_finger = fingers >= 3 && !pair_kept_canvas;
                    let expect_motion_after_join = match fingers {
                        1 => motion != Motion::Still,
                        2 => motion != Motion::Still,
                        _ => pair_kept_canvas,
                    };
                    let expect_motion_after_lift = match fingers {
                        1 => false,
                        2 => motion != Motion::Still,
                        _ => pair_kept_canvas,
                    };
                    let expect_intents: Vec<Intent> = if fingers == 1 {
                        match motion {
                            Motion::Still => vec![Intent::Tap(1)],
                            Motion::Rotate => vec![Intent::Drag(Axis::Vertical)],
                            _ => vec![Intent::Drag(Axis::Horizontal)],
                        }
                    } else if fingers == 2 {
                        match motion {
                            Motion::Still => vec![Intent::Tap(2)],
                            _ => vec![Intent::Transform],
                        }
                    } else if pair_kept_canvas {
                        vec![Intent::Transform]
                    } else {
                        let withdrawn_prior = matches!(landing, Landing::ThirdAt120ms) && motion != Motion::Still;
                        let mut expected = Vec::new();
                        if withdrawn_prior {
                            expected.push(Intent::Transform);
                        }
                        match motion {
                            Motion::Still if fingers <= 4 => expected.push(Intent::Tap(fingers as u8)),
                            Motion::Scrub if fingers <= 4 => expected.push(Intent::Scrub),
                            _ => {}
                        }
                        expected
                    };

                    assert_eq!(intents, expect_intents, "{case}: intents");
                    assert_eq!(motion_after_join, expect_motion_after_join, "{case}: motion after join");
                    assert_eq!(motion_after_lift, expect_motion_after_lift, "{case}: motion after lift");
                    assert!(!ignored_finger_moved_view, "{case}: third finger alone must never steer");
                    assert_eq!(suspends_after_join, three_finger, "{case}: suspends_navigation after join");
                    if fingers >= 2 {
                        assert_eq!(suspends_after_first_lift, three_finger, "{case}: suspends_navigation after lift");
                    }
                    if matches!(landing, Landing::ThirdAt120ms | Landing::ThirdAt300ms) {
                        assert_eq!(motion_before_join, motion != Motion::Still, "{case}: pair motion before join");
                    }
                }
            }
        }
    }
}

#[test]
fn canvas_single_hold_settles_and_uses_three_quarters_while_default_and_multi_finger_keep_400ms() {
    let ms = 1_000_000u64;
    let base = 1_000 * ms;
    let policy = Policy::logical(1.0);

    let mut still = Contacts::with_single_hold(SingleHold::Settling);
    still.contact(1, Phase::Down, Some([100.0, 100.0]), base, policy, true);
    assert_eq!(still.repeat_deadline(), Some(base + 300 * ms));
    assert_eq!(still.advance(base + 299 * ms), None);
    assert_eq!(still.advance(base + 300 * ms), Some(Intent::Hold));

    let a11y = Policy { hold_ms: 1000, ..policy };
    let mut slow_hold = Contacts::with_single_hold(SingleHold::Settling);
    slow_hold.contact(1, Phase::Down, Some([100.0, 100.0]), base, a11y, true);
    assert_eq!(slow_hold.repeat_deadline(), Some(base + 750 * ms));
    assert_eq!(slow_hold.advance(base + 749 * ms), None);
    assert_eq!(slow_hold.advance(base + 750 * ms), Some(Intent::Hold));

    let mut settle = Contacts::with_single_hold(SingleHold::Settling);
    settle.contact(1, Phase::Down, Some([100.0, 100.0]), base, policy, true);
    assert_eq!(settle.contact(1, Phase::Move, Some([106.0, 100.0]), base + 50 * ms, policy, true), None);
    assert_eq!(settle.repeat_deadline(), Some(base + 300 * ms));
    assert_eq!(settle.contact(1, Phase::Move, Some([112.0, 100.0]), base + 120 * ms, policy, true), Some(Intent::Drag(Axis::Horizontal)));
    assert_eq!(settle.repeat_deadline(), Some(base + 420 * ms));
    assert_eq!(settle.advance(base + 419 * ms), None);
    assert_eq!(settle.advance(base + 420 * ms), Some(Intent::Hold));

    let mut past = Contacts::with_single_hold(SingleHold::Settling);
    past.contact(1, Phase::Down, Some([100.0, 100.0]), base, policy, true);
    past.contact(1, Phase::Move, Some([116.1, 100.0]), base + 80 * ms, policy, true);
    assert_eq!(past.repeat_deadline(), None);
    past.contact(1, Phase::Move, Some([100.0, 100.0]), base + 120 * ms, policy, true);
    assert_eq!(past.repeat_deadline(), None, "crossing 2*slop cancels hold stickily");

    let mut pair = Contacts::with_single_hold(SingleHold::Settling);
    pair.contact(1, Phase::Down, Some([100.0, 100.0]), base, policy, true);
    pair.contact(2, Phase::Down, Some([200.0, 100.0]), base + 10 * ms, policy, true);
    assert_eq!(pair.repeat_deadline(), Some(base + 410 * ms), "two-finger hold stays 400 ms");
    pair.contact(1, Phase::Move, Some([108.0, 100.0]), base + 50 * ms, policy, true);
    assert_eq!(pair.repeat_deadline(), None, "two-finger hold cancels at 8 pt");

    let mut default = Contacts::default();
    default.contact(1, Phase::Down, Some([100.0, 100.0]), base, policy, true);
    assert_eq!(default.repeat_deadline(), Some(base + 400 * ms));
    default.contact(1, Phase::Move, Some([108.0, 100.0]), base + 50 * ms, policy, true);
    assert_eq!(default.repeat_deadline(), None);
}

#[test]
fn crossing_fingers_drop_large_turn_while_keeping_scale_and_pan_and_drives_tracks_drivers() {
    let policy = Policy::logical(1.);
    let mut c = Contacts::default();
    c.contact(1, Phase::Down, Some([80.0, 100.0]), 10, policy, true);
    c.contact(2, Phase::Down, Some([100.0, 100.0]), 20, policy, true);
    assert!(c.drives(1) && c.drives(2) && !c.drives(3));
    assert_eq!(c.contact(1, Phase::Move, Some([130.0, 100.0]), 30, policy, true), Some(Intent::Transform));
    let t = c.transform().unwrap();
    assert!((t.scale - 1.5).abs() < 1e-5 && t.rotation.abs() < 1e-6);
    assert!((t.to[0] - t.from[0] - 25.0).abs() < 1e-4 && (t.to[1] - t.from[1]).abs() < 1e-4);
    let deg133 = 133.0_f32.to_radians();
    let (s, co) = deg133.sin_cos();
    c.contact(1, Phase::Move, Some([100.0 + 30.0 * co, 100.0 + 30.0 * s]), 40, policy, true);
    let t2 = c.transform().unwrap();
    assert!((t2.rotation - deg133).abs() < 1e-3 && (t2.scale - 1.0).abs() < 1e-5);
    c.contact(3, Phase::Down, Some([200.0, 200.0]), 300_000_000, policy, true);
    assert!(c.drives(1) && c.drives(2) && !c.drives(3));
    c.contact(3, Phase::Cancel, None, 310_000_000, policy, true);
    c.contact(1, Phase::Up, None, 320_000_000, policy, true);
    assert!(!c.drives(1) && c.drives(2));
}
