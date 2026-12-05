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
    assert!(contacts.released_pair(policy).is_some());
    assert_eq!(contacts.contact(2, Phase::Up, None, 7, policy, true), None);
    assert!(contacts.released_pair(policy).is_none());
}

#[test]
fn coalesced_downs_use_the_latest_device_down_to_arm_a_hold_and_lifting_stops_it() {
    let mut contacts = Contacts::default();
    let policy = Policy { tap_ms: 200, slop: 5. };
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
