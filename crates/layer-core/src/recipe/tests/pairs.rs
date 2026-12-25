use super::*;
use super::cases::{opened, recipe_text};
use super::table::{MainOnly, Value as Set};

fn part(engine: Engine, size: f64, range: Option<[f64; 2]>) -> Part {
    let mut part = opened(&recipe_text("examples/stipple")).main;
    (part.engine, part.settings, part.rules, part.texture) = (engine, Settings::from([("size", Set::Number(size))]), Vec::new(), None);
    part.procreate = range.into_iter().flat_map(|[low, high]| [("min_size", Set::Number(low)), ("max_size", Set::Number(high))]).collect();
    part
}

fn sizes(main: &Part, second: Part) -> [f64; 2] {
    let second = beside(main, second, Join::Normal).0;
    [second.size_ratio, second.size_offset_px]
}

#[test]
fn a_second_brush_follows_the_main_brush_by_ratio_and_offset_or_keeps_its_size() {
    let ranged = |[low, high, size]: [f64; 3]| part(Engine::Procreate, size, Some([low, high]));
    for (main, second, wanted) in [
        ([10.0, 110.0, 60.0], [10.0, 110.0, 30.0], [1.0, 0.0]),
        ([0.0, 100.0, 50.0], [20.0, 70.0, 45.0], [0.5, 20.0]),
        ([100.0, 100.0, 100.0], [20.0, 300.0, 80.0], [0.0, 80.0]),
        ([100.0, 101.0, 100.5], [20.0, 300.0, 201.0], [0.0, 160.0]),
        ([10000.0, 10050.0, 10025.0], [1.0, 2000.0, 50.0], [0.0, 1000.5]),
        ([10.0, 200.0, 60.0], [24.0, 24.0, 24.0], [0.0, 24.0]),
    ] {
        assert_eq!(sizes(&ranged(main), ranged(second)), wanted, "{main:?} {second:?}");
    }
    for (main, second, wanted) in [(30.0, 60.0, [2.0, 0.0]), (30.0, 10.0, [0.33333333, 0.0]), (10.0, 5000.0, [0.0, 5000.0])] {
        assert_eq!(sizes(&part(Engine::Stamp, main, None), part(Engine::Stamp, second, None)), wanted, "{main} {second}");
    }
}

#[test]
fn a_second_brush_leaves_to_the_main_brush_what_only_that_can_have() {
    let main = part(Engine::Procreate, 20.0, None);
    let mut second = main.clone();
    second.settings.extend([("smoothing_strength", Set::Number(0.5)), ("blend_mode", Set::Word("multiply")), ("spacing", Set::Number(0.5))]);
    let (kept, left_off) = beside(&main, second.clone(), Join::Overlay);
    assert_eq!(left_off, [MainOnly::Path, MainOnly::Picture]);
    assert_eq!((kept.combine, kept.part.settings.into_iter().collect::<Vec<_>>()), (Join::Overlay, vec![("spacing", Set::Number(0.5))]));
    let mut alike = main.clone();
    alike.settings.insert("smoothing_strength", Set::Number(0.5));
    assert_eq!(beside(&alike, second, Join::Overlay).1, [MainOnly::Picture]);
}
