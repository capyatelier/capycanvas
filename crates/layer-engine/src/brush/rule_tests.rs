use super::*;
use layer_core::recipe::{Reading, Recipe, compile, read};
use serde_json::{Value, json};

const REFERENCE: &str = include_str!("../../tests/fixtures/recipe-values.jsonl");

fn opened(json: &Value) -> Recipe {
    match read(json.to_string().as_bytes()) { Reading::Recipe(recipe) => *recipe, other => panic!("{other:?}\n{json}") }
}

fn brush_of(json: &Value) -> BrushSnapshot { compile(&opened(json), &|_, name| Some(name.into())).unwrap().brush }

fn stamp(settings: Value, rules: Value) -> Value {
    json!({"format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "A", "tool": "brush",
        "parts": [{"id": "main", "engine": "stamp", "settings": settings, "tip": {"shape": "round"}, "rules": rules}]})
}

fn number(json: &Value) -> f32 { json.as_f64().unwrap() as f32 }

fn target_of(id: &str) -> BrushTarget {
    match id {
        "size" => BrushTarget::Diameter,
        "aspect" => BrushTarget::Aspect,
        "angle" => BrushTarget::Rotation,
        "hardness" => BrushTarget::Hardness,
        "shift_along" => BrushTarget::ShiftAlong,
        "shift_across" => BrushTarget::ShiftAcross,
        "flow" => BrushTarget::Flow,
        "stamp_opacity" => BrushTarget::Opacity,
        "spacing" => BrushTarget::Spacing,
        "scatter_along" => BrushTarget::ScatterAlong,
        "scatter_across" => BrushTarget::ScatterAcross,
        "grain_depth" => BrushTarget::GrainDepth,
        "charge" => BrushTarget::Deposit,
        "dilution" => BrushTarget::Dilution,
        "pull" => BrushTarget::Pull,
        "count" => BrushTarget::Count,
        "hue_shift" => BrushTarget::Hue,
        "saturation_shift" => BrushTarget::Saturation,
        "lightness_shift" => BrushTarget::Lightness,
        "second_color_mix" => BrushTarget::SecondaryColor,
        _ => panic!("{id}"),
    }
}

#[test]
fn rules_come_to_the_values_of_the_reference_evaluator() {
    for (line, case) in REFERENCE.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).enumerate() {
        let brush = brush_of(&case["recipe"]);
        let mut stroke = DabGenerator { stroke_seed: case["seed"].as_u64().unwrap() as u32, barrel_twist: case["barrel"] == true, ..Default::default() };
        for (place, pen) in case["pens"].as_array().unwrap().iter().enumerate() {
            let [pressure, tilt, twist, direction, speed, distance] = std::array::from_fn(|i| number(&pen["pen"][i]));
            let point = StrokePoint { tilt: [tilt, 0.0], twist, ..crate::test_support::point(0.0, 0.0, pressure, 0) };
            let point = DynamicPoint { speed, direction_turns: direction, stroke_distance: distance, ..stroke.characterize(point) };
            let inputs = stroke.rule_inputs(point, &brush, pen["variant"].as_u64().unwrap() as u32, pen["stamp"].as_u64().unwrap() as u32 - 1);
            let mut values = stroke.mapped_values(&inputs, &brush, None);
            if let Some(image) = pen["image"].as_u64().and_then(|image| brush.tip_images.get(image as usize)) { inputs.apply(&brush, &image.rules, &mut values, None); }
            let near = |id: &str, value: f32, wanted: &Value| {
                let wanted = number(wanted);
                assert!((value - wanted).abs() <= 1e-4 * wanted.abs().max(1.0), "case {line}, pen {place}, {id}: {value}, not {wanted}");
            };
            let ids = || case["ids"].as_array().unwrap().iter().map(|id| id.as_str().unwrap());
            for (id, wanted) in ids().zip(pen["raw"].as_array().unwrap()) {
                let slider = match id { "scatter_along" => brush.path.jitter_along, "scatter_across" => brush.path.jitter_across, _ => 0.0 };
                let value = *values.at(target_of(id)) + slider;
                near(id, if id == "angle" { value.to_degrees() } else { value }, wanted);
            }
            let laid = stroke.resolved(&mut Evaluation::default(), inputs, &brush, &values, None, None);
            for (id, wanted) in ids().zip(pen["final"].as_array().unwrap()) {
                near(id, match id {
                    "size" => tip_diameter(&brush, values.diameter),
                    "aspect" => laid.roundness.recip(),
                    "flow" => laid.dab.flow,
                    "stamp_opacity" => laid.values.opacity,
                    "hardness" => laid.dab.hardness,
                    "grain_depth" => laid.dab.material[0],
                    "pull" => laid.dab.material[1],
                    "charge" => laid.dab.material[2],
                    "dilution" => laid.dab.dilution,
                    "spacing" => laid.spacing,
                    _ => continue,
                }, wanted);
            }
        }
    }
}

fn stroke(brush: &BrushSnapshot) -> Vec<Dab> { stroke_toward([1.0, 0.0], brush) }

fn stroke_toward([x, y]: [f32; 2], brush: &BrushSnapshot) -> Vec<Dab> {
    let points: Vec<_> = (0..=60).map(|i| crate::test_support::point(i as f32 * 10.05 * x, i as f32 * 10.05 * y, 0.5, i * 4_000)).collect();
    let stroke = Stroke::new(StrokeId(5), layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)), layer_core::StrokeTool::Brush, brush.clone(), points).unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

fn with_images(order: &str, count: usize, images: Value) -> Value {
    let mut recipe = stamp(json!({"size": 20, "spacing": 0.5, "count": count}), json!([]));
    recipe["parts"][0]["tip"] = json!({"shape": "images", "order": order, "images": images});
    recipe
}

#[test]
fn factors_and_additions_are_limited_one_by_one() {
    let size = |rules: Value| 2.0 * stroke(&brush_of(&stamp(json!({"size": 2}), rules)))[0].radii[0];
    let rule = |id: &str, how: &str, value: f64| json!({"id": id, "target": "size", "how": how, "value": value});
    assert_eq!(size(json!([rule("a", "multiply", 32768.0), rule("b", "multiply", 2.0), rule("c", "multiply", 0.125)])), 8192.0);
    assert_eq!(size(json!([rule("c", "multiply", 32768.0), rule("b", "multiply", 2.0), rule("a", "multiply", 0.125)])), 16384.0);
    assert_eq!(size(json!([rule("a", "add", 32768.0), rule("b", "add", 32768.0), rule("c", "add", -32760.0)])), 10.0);
    assert_eq!(size(json!([rule("a", "add", 4.0), rule("b", "multiply", 3.0)])), 10.0);
}

#[test]
fn additions_count_after_every_factor_wherever_they_stand() {
    let rules = json!([
        {"id": "a", "target": "size", "how": "multiply", "value": 3}, {"id": "b", "target": "size", "how": "add", "value": 4},
        {"id": "c", "target": "hardness", "how": "multiply", "value": 0.5},
    ]);
    let brush = brush_of(&stamp(json!({"size": 2}), rules));
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let brush = BrushSnapshot { mappings: order.map(|index| brush.mappings[index].clone()).into(), ..brush.clone() };
        assert_eq!(2.0 * stroke(&brush)[0].radii[0], 10.0, "{order:?}");
        assert_eq!(brush.target_range(BrushTarget::Diameter), (10.0, 10.0), "{order:?}");
    }
}

#[test]
fn a_rule_keeps_its_random_numbers_when_others_come_and_go() {
    let turn = json!({"id": "turn", "target": "angle", "how": "add", "by": "random", "out": [-180, 180]});
    let other = json!({"id": "a", "target": "hardness", "how": "multiply", "by": "random", "out": [0, 1]});
    let angles = |rules: Value| stroke(&brush_of(&stamp(json!({}), rules))).iter().map(|dab| dab.rotation).collect::<Vec<_>>();
    let alone = angles(json!([turn]));
    assert!(alone.windows(2).any(|pair| pair[0] != pair[1]));
    assert_eq!(angles(json!([other, turn])), alone);
    assert_eq!(angles(json!([turn, other])), alone);
    let mut renamed = turn.clone();
    renamed["id"] = json!("roll");
    assert_ne!(angles(json!([renamed])), alone);
}

#[test]
fn the_tip_prints_the_next_image_that_fits() {
    let images = json!([
        {"id": "a", "image": "a".repeat(64), "when": {"stamp": [null, 2]}}, {"id": "b", "image": "b".repeat(64), "when": {"stamp": [null, 5]}},
        {"id": "c", "image": "c".repeat(64), "when": {"stamp": [4, 9]}},
    ]);
    let printed = |order, count| {
        stroke(&brush_of(&with_images(order, count, images.clone()))).iter().map(|dab| (dab.center.x / 10.0 + 1.5) as u32 * 10 + dab.previous[3] as u32).collect::<Vec<_>>()
    };
    assert_eq!(printed("repeat", 1), [10, 21, 31, 42, 51, 62, 72, 82, 92]);
    assert_eq!(printed("back_and_forth", 1), [10, 21, 31, 42, 51, 62, 72, 82, 92]);
    assert_eq!(printed("once", 1), [10, 21, 31, 42, 52, 62, 72, 82, 92]);
    assert_eq!(printed("repeat", 2)[..10], [10, 11, 20, 21, 31, 31, 42, 41, 52, 51]);
    assert_eq!(printed("back_and_forth", 2)[..10], [10, 11, 20, 21, 31, 31, 42, 41, 52, 51]);
}

#[test]
fn images_come_up_by_their_weight() {
    let images = |weights: [f64; 3]| json!([0, 1, 2].map(|i| json!({"id": format!("i{i}"), "image": i.to_string().repeat(64), "weight": weights[i]})));
    let mut recipe = with_images("random", 60, images([1.0, 6.0, 3.0]));
    recipe["parts"][0]["settings"]["spacing"] = json!(0.05);
    let dabs = stroke(&brush_of(&recipe));
    let share = |image: f32| dabs.iter().filter(|dab| dab.previous[3] == image).count() as f64 / dabs.len() as f64;
    for (image, wanted) in [(0.0, 0.1), (1.0, 0.6), (2.0, 0.3)] { assert!((share(image) - wanted).abs() < 0.01, "{image}: {}", share(image)); }
}

#[test]
fn an_image_changes_only_its_own_prints() {
    let plain = json!([{"id": "a", "image": "a".repeat(64)}, {"id": "b", "image": "b".repeat(64)}]);
    let mut ruled = plain.clone();
    ruled[1]["rules"] = json!([
        {"id": "big", "target": "size", "how": "multiply", "value": 3}, {"id": "side", "target": "shift_across", "how": "add", "value": 0.5},
        {"id": "ahead", "target": "shift_along", "how": "add", "value": -0.25}, {"id": "thin", "target": "flow", "how": "replace", "value": 0.25},
    ]);
    let [plain, ruled] = [plain, ruled].map(|images| stroke(&brush_of(&with_images("repeat", 1, images))));
    assert_eq!(plain.len(), ruled.len());
    for (a, b) in plain.iter().zip(&ruled) {
        if a.previous[3] == 0.0 { assert_eq!(a, b); continue; }
        assert_eq!([b.radii[0], b.flow], [3.0 * a.radii[0], 0.25 * a.flow]);
        assert!((b.center.x - a.center.x + 15.0).abs() < 1e-3 && (b.center.y - a.center.y - 30.0).abs() < 1e-3, "{:?} from {:?}", b.center, a.center);
    }
}

#[test]
fn rules_thin_the_paint_and_fade_each_stamp() {
    let fades = |target: &str| json!([{"id": "fade", "target": target, "how": "multiply", "by": "stamp", "in": [1, 5], "out": [0, 1]}]);
    let of = |settings: Value, target: &str, lane: fn(&Dab) -> f32| stroke(&brush_of(&stamp(settings, fades(target))))[..6].iter().map(lane).collect::<Vec<_>>();
    assert_eq!(of(json!({"dilution": 0.8}), "dilution", |dab| dab.dilution), [0.0, 0.2, 0.4, 0.6, 0.8, 0.8]);
    assert_eq!(of(json!({"charge": 0.8}), "charge", |dab| dab.material[2]), [0.0, 0.2, 0.4, 0.6, 0.8, 0.8]);
    assert_eq!(of(json!({"stamp_opacity": 0.8}), "stamp_opacity", |dab| dab.color_rgba_linear[3]), [0.0, 0.2, 0.4, 0.6, 0.8, 0.8]);
}

#[test]
fn shifts_turn_with_the_stroke() {
    let shifted = brush_of(&stamp(json!({"size": 20}), json!([
        {"id": "ahead", "target": "shift_along", "how": "add", "value": 0.5}, {"id": "side", "target": "shift_across", "how": "add", "value": 0.25},
    ])));
    let first = |heading| stroke_toward(heading, &shifted)[3].center;
    let still = |heading| stroke_toward(heading, &brush_of(&stamp(json!({"size": 20}), json!([]))))[3].center;
    for (heading, [x, y]) in [([1.0, 0.0], [10.0, 5.0]), ([0.0, 1.0], [-5.0, 10.0]), ([-1.0, 0.0], [-10.0, -5.0])] {
        let (from, to) = (still(heading), first(heading));
        assert!((to.x - from.x - x).abs() < 1e-3 && (to.y - from.y - y).abs() < 1e-3, "{heading:?}: {from:?} to {to:?}");
    }
}

#[test]
fn the_sumi_recipe_lays_the_stamps_of_its_preset() {
    let settled = |mappings: &Arc<[layer_core::BrushMapping]>| mappings.iter().filter(|m| m.target != BrushTarget::ScatterAcross).cloned().map(|mut m| {
        if matches!(m.sensor, BrushSensor::Random | BrushSensor::StrokeRandom) { (m.output_bias, m.output_scale) = (m.output_bias + m.output_scale * m.sample(0.5), 0.0); }
        m
    }).collect::<Arc<[_]>>();
    let mut preset = layer_core::default_brush(layer_core::DefaultBrushPreset::Sumi);
    let mut recipe = brush_of(&serde_json::from_str(include_str!("../../tests/fixtures/sumi-recipe.json")).unwrap());
    for brush in [&mut preset, &mut recipe] { brush.mappings = settled(&brush.mappings); }
    recipe.tip_images = recipe.tip_images.iter().cloned().map(|mut image| { image.rules = settled(&image.rules); image }).collect::<Vec<_>>().into();
    for heading in [[1.0, 0.0], [-0.6, 0.8]] {
        let [old, new] = [&preset, &recipe].map(|brush| stroke_toward(heading, brush));
        assert_eq!(old.len(), new.len());
        for (i, (old, new)) in old.iter().zip(&new).enumerate() {
            let off = [old.center.x - new.center.x, old.center.y - new.center.y, old.radii[0] - new.radii[0], old.radii[1] - new.radii[1], old.flow - new.flow];
            assert!(off.iter().all(|off| off.abs() < 1e-3) && old.previous[3] == new.previous[3], "stamp {}: {old:?} and {new:?}", i + 1);
            let turned = old.rotation[0] * new.rotation[1] - old.rotation[1] * new.rotation[0];
            assert!(turned.abs() < 5e-4 || [3, 4].contains(&i), "stamp {}: turned by {turned}", i + 1);
        }
    }
}
