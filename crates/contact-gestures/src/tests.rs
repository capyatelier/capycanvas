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
