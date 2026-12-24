use contact_gestures::{Contacts, ControlMotion::{Eligible, Left}, Intent, Phase::{Down, Move, Up}, Policy};

#[test]
fn one_retired_sample_is_enough_for_an_in_bounds_release() {
    let policy = Policy::logical(1.0);
    for (name, base, moves, end) in [
        ("TWICE", 1081, &[220.][..], 305.),
        ("TWICE", 1081, &[259.][..], 383.),
        ("STALE", 1001, &[155., 270., 383.][..], 383.),
        ("return", 1001, &[143., 135.][..], 135.),
        ("Up only", 1001, &[][..], 143.),
    ] {
        for retire in [false, true] {
            let mut c = Contacts::default();
            let at = |i: u64| (base + i * 16) * 1_000_000;
            assert_eq!(c.contact_control(47, Down, Some([135., 575.]), at(0), policy, Eligible), None);
            for (i, x) in moves.iter().enumerate() {
                if i == 0 {
                    assert!(*x - 135. >= policy.slop);
                }
                let gate = if retire && i == 0 { Left } else { Eligible };
                assert_eq!(c.contact_control(47, Move, Some([*x, 575.]), at(i as u64 + 1), policy, gate), None);
            }
            let gate = if retire && moves.is_empty() { Left } else { Eligible };
            let got = c.contact_control(47, Up, Some([end, 575.]), at(moves.len() as u64 + 1), policy, gate);
            assert_eq!(got, (!retire).then_some(Intent::Tap(1)), "{name} end={end} retired={retire}");
        }
    }
}
