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

const SECOND_REFERENCE: &str = include_str!("../../tests/fixtures/second-brush-values.jsonl");

fn fixture_text(name: &str) -> &'static str {
    match name {
        "ink.json" => include_str!("../../tests/fixtures/ink.json"),
        "pastel.json" => include_str!("../../tests/fixtures/pastel.json"),
        "dual-complete.json" => include_str!("../../tests/fixtures/dual-complete.json"),
        "two-colors-and-second.json" => include_str!("../../tests/fixtures/two-colors-and-second.json"),
        other => panic!("unknown fixture {other}"),
    }
}

fn compiled_fixture(name: &str) -> BrushSnapshot {
    let recipe = match read(fixture_text(name).as_bytes()) {
        Reading::Recipe(recipe) => *recipe,
        other => panic!("{name}: {other:?}"),
    };
    compile(&recipe, &|_, id| Some(id.into())).unwrap_or_else(|e| panic!("{name}: {e:?}")).brush
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let mut d = (a - b).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI { d -= std::f32::consts::TAU; }
    d.abs()
}

fn grouped_dabs(brush: &BrushSnapshot, stroke_id: StrokeId, points: &[StrokePoint], group: usize) -> Vec<Dab> {
    let mut generator = DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(stroke_id, brush);
    let mut dabs = Vec::new();
    for chunk in points.chunks(group) {
        for &pt in chunk {
            generator.append(pt, brush, &mut dabs);
        }
        generator.drain_second(&mut dabs);
    }
    generator.finish(brush, &mut dabs);
    generator.drain_second(&mut dabs);
    dabs
}

fn crossing_stroke(low_first: bool) -> Vec<StrokePoint> {
    (0..=48)
        .map(|i| {
            let t = i as f32 / 48.0;
            let wave = if low_first {
                if t < 0.3 { 0.25 + 0.1 * (t / 0.3) } else if t < 0.65 { 0.85 - 0.1 * ((t - 0.3) / 0.35) } else { 0.25 }
            } else {
                if t < 0.3 { 0.85 - 0.1 * (t / 0.3) } else if t < 0.65 { 0.25 + 0.1 * ((t - 0.3) / 0.35) } else { 0.85 }
            };
            let x = 24.0 + 720.0 * t;
            let y = 160.0 + 48.0 * (t * std::f32::consts::PI * 2.0).sin();
            let lean = 0.15 + 1.05 * t;
            StrokePoint {
                tilt: [lean * (t * 2.0).cos(), lean * (t * 2.0).sin()],
                ..crate::test_support::point(x, y, wave, i * 8_000)
            }
        })
        .collect()
}

#[test]
fn second_brush_pairs_match_reference_evaluator_at_two_sizes() {
    for (line, case) in SECOND_REFERENCE.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).enumerate() {
        let name = case["fixture"].as_str().unwrap();
        let scale = case["scale"].as_f64().unwrap() as f32;
        let which = case["which"].as_str().unwrap();
        let stroke_id = StrokeId(case["stroke_id"].as_u64().unwrap());
        let mut main = compiled_fixture(name);
        main.diameter *= scale;
        let brush = if which == "main" { main } else { main.second_brush.as_ref().unwrap().resolved_brush(&main) };
        assert!((brush.resolved_diameter() - number(&case["base_size"])).abs() <= 1e-4, "case {line} ({name} x{scale} {which}) base size");
        let stroke_seed = mix_seed(brush.seed, stroke_id.0);
        let mut stroke = DabGenerator { stroke_seed, ..Default::default() };
        for (place, pen) in case["pens"].as_array().unwrap().iter().enumerate() {
            let [pressure, tilt, twist, direction, speed, distance] = std::array::from_fn(|i| number(&pen["pen"][i]));
            let point = StrokePoint { tilt: [tilt, 0.0], twist, ..crate::test_support::point(0.0, 0.0, pressure, 0) };
            let point = DynamicPoint { speed, direction_turns: direction, stroke_distance: distance, ..stroke.characterize(point) };
            let dab_index = pen["stamp"].as_u64().unwrap() as u32 - 1;
            let base_variant = pen["variant"].as_u64().unwrap() as u32;
            let copy_variant = pen["copy_variant"].as_u64().unwrap() as u32;
            assert_eq!(base_variant, stamp_dab_seed(stroke_seed, dab_index, 0));
            assert_eq!(copy_variant, stamp_dab_seed(stroke_seed, dab_index, 1));
            let base_inputs = stroke.rule_inputs(point, &brush, base_variant, dab_index);
            let fit_got: Vec<bool> = (0..brush.tip.assets().len())
                .map(|i| brush.tip_images.get(i).is_none_or(|img| base_inputs.hold(&brush, &img.when)))
                .collect();
            let fit_want: Vec<bool> = pen["fitting"].as_array().unwrap().iter().map(|v| v.as_bool().unwrap()).collect();
            assert_eq!(fit_got, fit_want, "case {line} ({name} x{scale} {which}) pen {place} fitting");

            let mut values = stroke.mapped_values(&base_inputs, &brush, None);
            let laid_base = stroke.resolved(&mut Evaluation::default(), base_inputs, &brush, &values, None, None);
            let gap_got = (tip_diameter(&brush, values.diameter) * laid_base.spacing + brush.path.spacing_offset_px).max(MIN_DAB_DISTANCE);
            let gap_want = number(&pen["gap"]);
            assert!((gap_got - gap_want).abs() <= 1e-3 * gap_want.abs().max(1.0), "case {line} ({name} x{scale} {which}) pen {place} gap: {gap_got} vs {gap_want}");

            let copy_inputs = stroke.rule_inputs(point, &brush, copy_variant, dab_index);
            if let Some(image) = pen["image"].as_u64().and_then(|image| brush.tip_images.get(image as usize)) {
                copy_inputs.apply(&brush, &image.rules, &mut values, None);
            }
            let laid = stroke.resolved(&mut Evaluation::default(), RuleInputs { variant: base_variant, ..copy_inputs }, &brush, &values, None, None);
            for (id, wanted) in case["ids"].as_array().unwrap().iter().map(|id| id.as_str().unwrap()).zip(pen["final"].as_array().unwrap()) {
                let wanted = number(wanted);
                let got = match id {
                    "size" => tip_diameter(&brush, values.diameter),
                    "aspect" => laid.roundness.recip(),
                    "flow" => laid.dab.flow,
                    "spacing" => laid.spacing,
                    "dilution" => laid.dab.dilution,
                    "angle" => values.rotation.to_degrees(),
                    "count" => values.count.round().clamp(1.0, f32::from(layer_core::MAX_BRUSH_STAMP_COUNT)),
                    "scatter_across" => (brush.path.jitter_across + values.scatter_across).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS),
                    "shift_across" => values.shift[1].clamp(-layer_core::MAX_BRUSH_SHIFT_DIAMETERS, layer_core::MAX_BRUSH_SHIFT_DIAMETERS),
                    other => panic!("unexpected target {other}"),
                };
                assert!((got - wanted).abs() <= 1e-4 * wanted.abs().max(1.0), "case {line} ({name} x{scale} {which}) pen {place} {id}: {got} vs {wanted}");
            }
        }
    }
}

#[test]
fn dual_complete_and_two_colors_cross_every_condition_both_ways_at_two_sizes() {
    let stroke_id = StrokeId(77);
    for (name, second_offset) in [("dual-complete.json", 6.0_f64), ("two-colors-and-second.json", 0.0_f64)] {
        for scale in [1.0_f32, 2.0_f32] {
            let mut brush = compiled_fixture(name);
            brush.diameter *= scale;
            let main_base = brush.resolved_diameter();
            let second_resolved = brush.second_brush.as_ref().unwrap().resolved_brush(&brush);
            let second_base = second_resolved.resolved_diameter();
            assert_eq!(second_base, (second_offset + 1.4 * f64::from(main_base)) as f32);
            let main_seed = mix_seed(brush.seed, stroke_id.0);
            let sec_seed = mix_seed(second_resolved.seed, stroke_id.0);
            assert_ne!(main_seed, sec_seed);

            for low_first in [true, false] {
                let points = crossing_stroke(low_first);
                let dabs = grouped_dabs(&brush, stroke_id, &points, points.len());
                let main_dabs: Vec<_> = dabs.iter().copied().filter(|d| !d.is_second_tip()).collect();
                let sec_dabs: Vec<_> = dabs.iter().copied().filter(|d| d.is_second_tip()).collect();
                assert!(main_dabs.len() > 20 && sec_dabs.len() > 20, "{name} x{scale} low_first={low_first}");

                for (idx, dab) in main_dabs.iter().enumerate() {
                    let p = dab.contact[0];
                    assert_eq!(dab.previous[3], 0.0, "{name} main stamp {idx} image");
                    let want_size = main_base * (0.3 + 0.7 * p);
                    assert!((dab.radii[0] * 2.0 - want_size).abs() <= 1e-3, "{name} main stamp {idx} size");
                    let want_flow = 0.95 * (0.2 + 0.8 * p);
                    assert!((dab.flow - want_flow).abs() <= 1e-4, "{name} main stamp {idx} flow");
                    let variant = stamp_dab_seed(main_seed, idx as u32, 1);
                    let want_angle = dab.previous_contact[2] + signed_unit(hash32(variant ^ 0x967a_889b)) * 0.02 * std::f32::consts::TAU;
                    let got_angle = dab.rotation[1].atan2(dab.rotation[0]);
                    assert!(angle_diff(got_angle, want_angle) <= 1e-4, "{name} main stamp {idx} angle: {got_angle} vs {want_angle}");
                }

                let mut cursor = 0usize;
                let mut stamp_idx = 0u32;
                let mut saw_low_only_0 = 0usize;
                let mut saw_high_0 = 0usize;
                let mut saw_high_1 = 0usize;
                let mut saw_count_6 = 0usize;
                let mut saw_count_3 = 0usize;
                while cursor < sec_dabs.len() {
                    let expected_copies = if stamp_idx < 3 { 6usize } else { 3usize };
                    assert!(cursor + expected_copies <= sec_dabs.len(), "{name} second stamp {stamp_idx} short copies");
                    if expected_copies == 6 { saw_count_6 += 1; } else { saw_count_3 += 1; }
                    let p = sec_dabs[cursor].contact[0];
                    let dist = sec_dabs[cursor].contact[2];
                    for copy in 0..expected_copies {
                        let dab = sec_dabs[cursor + copy];
                        assert_eq!(dab.contact[0], p, "{name} second stamp {stamp_idx} copy {copy} pressure");
                        assert_eq!(dab.contact[2], dist, "{name} second stamp {stamp_idx} copy {copy} distance");
                        let want_size = second_base * (1.3 - 0.5 * p);
                        assert!((dab.radii[0] * 2.0 - want_size).abs() <= 1e-3, "{name} second stamp {stamp_idx} size: {} vs {want_size}", dab.radii[0] * 2.0);
                        let want_flow = 0.8 * p;
                        assert!((dab.flow - want_flow).abs() <= 1e-4, "{name} second stamp {stamp_idx} flow");
                        let variant = stamp_dab_seed(sec_seed, stamp_idx, copy as u32 + 1);
                        let want_angle = signed_unit(hash32(variant ^ 0x967a_889b)) * std::f32::consts::TAU;
                        let got_angle = dab.rotation[1].atan2(dab.rotation[0]);
                        assert!(angle_diff(got_angle, want_angle) <= 1e-4, "{name} second stamp {stamp_idx} copy {copy} angle");
                        let img = dab.previous[3] as u32;
                        if p < 0.5 {
                            assert_eq!(img, 0, "{name} second stamp {stamp_idx} p={p} must only pick speck-1");
                            saw_low_only_0 += 1;
                        } else {
                            let want_img = hash32(variant ^ 0x5f37_59df) % 2;
                            assert_eq!(img, want_img, "{name} second stamp {stamp_idx} p={p} random image");
                            if img == 0 { saw_high_0 += 1; } else { saw_high_1 += 1; }
                        }
                    }
                    cursor += expected_copies;
                    stamp_idx += 1;
                }
                assert_eq!(saw_count_6, 3, "{name} x{scale} low_first={low_first} stamps 1..=3 count=6");
                assert!(saw_count_3 >= 3, "{name} x{scale} low_first={low_first} stamps 4+ count=3");
                assert!(saw_low_only_0 > 0 && saw_high_0 > 0 && saw_high_1 > 0, "{name} x{scale} low_first={low_first} must cross pressure 0.5 both ways");
            }
        }
    }
}

#[test]
fn ink_and_pastel_cross_every_condition_and_use_own_size_and_seed() {
    let stroke_id = StrokeId(91);
    for low_first in [true, false] {
        let points = crossing_stroke(low_first);
        for scale in [1.0_f32, 2.0_f32] {
            let mut ink = compiled_fixture("ink.json");
            ink.diameter *= scale;
            let dabs = grouped_dabs(&ink, stroke_id, &points, points.len());
            let main: Vec<_> = dabs.iter().copied().filter(|d| !d.is_second_tip()).collect();
            let flick: Vec<_> = dabs.iter().copied().filter(|d| d.is_second_tip()).collect();
            assert_eq!(main[0].previous[3], 0.0, "ink reed stamp 2 prints split");
            assert_eq!(main[1].previous[3], 0.0, "ink reed stamp 3 prints split");
            assert!(main[2..].iter().all(|d| d.previous[3] == 1.0), "ink reed stamps 4+ print hairs");
            assert_eq!([flick[0].previous[3], flick[1].previous[3]], [0.0, 0.0], "ink flick stamp 1 prints two landing copies");
            assert!(flick[2..].iter().all(|d| d.previous[3] == 1.0 && d.contact[0] >= 0.5), "ink flick stamps 2+ only print drops at pressure >= 0.5");
            assert!(flick.len() > 2, "ink flick must print drops on high-pressure half");

            let mut pastel = compiled_fixture("pastel.json");
            pastel.diameter *= scale;
            let pdabs = grouped_dabs(&pastel, stroke_id, &points, points.len());
            let chalk: Vec<_> = pdabs.iter().copied().filter(|d| !d.is_second_tip()).collect();
            let salt: Vec<_> = pdabs.iter().copied().filter(|d| d.is_second_tip()).collect();
            assert!(!chalk.is_empty() && !salt.is_empty());
            for dab in &salt {
                let p = dab.contact[0];
                let base_w = 16.0 * (0.5 + 0.5 * p);
                if dab.previous[3] == 1.0 {
                    assert!(p >= 0.4, "pastel salt fine only prints at pressure >= 0.4");
                    assert!((dab.radii[0] * 2.0 - base_w).abs() <= 1e-3, "pastel salt stays 16 px at main scale {scale}");
                } else {
                    assert!(dab.radii[0] * 2.0 >= base_w - 1e-3 && dab.radii[0] * 2.0 <= base_w * 2.0 + 1e-3, "pastel salt coarse bloom in [1, 2]x of 16 px");
                }
            }
        }
    }
}

#[test]
fn second_brush_64bit_size_formula_and_rule_multiplication() {
    let recipe_json = json!({
        "format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "Precise", "tool": "brush",
        "parts": [
            {"id": "main", "engine": "stamp", "settings": {"size": 327.6801, "spacing": 0.5}, "tip": {"shape": "round"}},
            {"id": "sub", "engine": "stamp", "combine": "normal",
                "settings": {"size_ratio": 100, "size_offset_px": -32768, "spacing": 0.5},
                "tip": {"shape": "round"},
                "rules": [{"id": "grow", "target": "size", "how": "multiply", "value": 1024}]}
        ]
    });
    let brush = brush_of(&recipe_json);
    let points = [
        crate::test_support::point(20.0, 20.0, 1.0, 0),
        crate::test_support::point(60.0, 20.0, 1.0, 20_000),
    ];
    let dabs = grouped_dabs(&brush, StrokeId(12), &points, 2);
    let sec = dabs.iter().find(|d| d.is_second_tip()).expect("second dab");
    assert!((sec.radii[0] * 2.0 - 10.24).abs() < 1e-4, "got {}", sec.radii[0] * 2.0);
}

#[test]
fn second_brush_recipes_are_grouping_invariant_and_share_randoms_when_mirrored() {
    let points = crossing_stroke(true);
    let guide = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Symmetry {
            center: Point { x: 400.0, y: 160.0 },
            end: Point { x: 400.0, y: 0.0 },
            mode: layer_core::SymmetryMode::Mirror,
            sections: 2,
        },
    )
    .geometry
    .symmetry()
    .unwrap();
    for name in ["ink.json", "pastel.json", "dual-complete.json", "two-colors-and-second.json"] {
        let brush = compiled_fixture(name);
        let all = grouped_dabs(&brush, StrokeId(33), &points, points.len());
        let by1 = grouped_dabs(&brush, StrokeId(33), &points, 1);
        let by3 = grouped_dabs(&brush, StrokeId(33), &points, 3);
        let split = |dabs: &[Dab]| -> (Vec<Dab>, Vec<Dab>) {
            (dabs.iter().copied().filter(|d| !d.is_second_tip()).collect(),
             dabs.iter().copied().filter(|d| d.is_second_tip()).collect())
        };
        let (all_m, all_s) = split(&all);
        let (by1_m, by1_s) = split(&by1);
        let (by3_m, by3_s) = split(&by3);
        assert!(!all_m.is_empty() && !all_s.is_empty(), "{name}");
        assert_eq!((&by1_m, &by1_s), (&all_m, &all_s), "{name}: 1-by-1 != all-at-once");
        assert_eq!((&by3_m, &by3_s), (&all_m, &all_s), "{name}: 3-by-3 != all-at-once");

        let mut style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        style.symmetry = Some(layer_render::DabSymmetry { guide, placed: false });
        let mut placed = Vec::new();
        crate::symmetry::place(&mut style, &all, &mut placed);
        assert_eq!(placed.len(), all.len() * 2, "{name}");
        for &[a, b] in placed.as_chunks::<2>().0 {
            assert_eq!(a.is_second_tip(), b.is_second_tip(), "{name}");
            assert_eq!(a.radii, b.radii, "{name} mirrored radii");
            assert_eq!(a.flow, b.flow, "{name} mirrored flow");
            assert_eq!(a.previous[3], b.previous[3], "{name} mirrored image");
            assert!((a.center.x + b.center.x - 800.0).abs() < 1e-3 && (a.center.y - b.center.y).abs() < 1e-3, "{name} mirrored center");
            assert!((a.rotation[0] + b.rotation[0]).abs() < 1e-4 && (a.rotation[1] - b.rotation[1]).abs() < 1e-4, "{name} mirrored angle");
            assert_eq!(a.texture_sign[1], -b.texture_sign[1], "{name} mirrored flip");
        }
    }
}

#[test]
fn stroke_color_for_includes_asymmetric_stroke_random_color_rules() {
    let recipe_json = json!({
        "format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "Hue", "tool": "brush",
        "parts": [{"id": "main", "engine": "stamp", "settings": {"size": 24, "spacing": 0.5},
            "tip": {"shape": "round"},
            "rules": [{"id": "shift", "target": "hue_shift", "how": "add", "by": "stroke_random", "out": [0.1, 0.4]}]}]
    });
    let mut brush = brush_of(&recipe_json);
    brush.color_rgba_linear = [0.7, 0.25, 0.15, 1.0];
    let points = [
        crate::test_support::point(20.0, 20.0, 0.8, 0),
        crate::test_support::point(80.0, 20.0, 0.8, 16_000),
    ];
    for id in 1u64..=8 {
        let dabs = grouped_dabs(&brush, StrokeId(id), &points, 2);
        let main = dabs[0].color_rgba_linear;
        let stroke_rgb = DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(id), &brush);
        assert_eq!(stroke_rgb.map(f32::to_bits), [main[0], main[1], main[2]].map(f32::to_bits), "stroke {id}");
    }
}
