use super::*;
use crate::{BrushOptions, BrushSnapshot, BrushTarget, DefaultBrushPreset};
use serde_json::json;
use std::sync::Arc;

pub(super) fn recipe_text(name: &str) -> String {
    let case = cases().find(|case| case["title"] == name).unwrap();
    case["recipe"].as_str().unwrap().to_owned()
}

pub(super) fn cases() -> impl Iterator<Item = Json> {
    include_str!("fixtures/cases.jsonl").lines().map(|line| serde_json::from_str(line).unwrap())
}

pub(super) fn opened(text: &str) -> Recipe {
    match read(text.as_bytes()) { Reading::Recipe(recipe) => *recipe, other => panic!("{other:?}\n{text}") }
}

fn mistakes(json: &Json) -> Vec<String> {
    match read(json.to_string().as_bytes()) {
        Reading::Mistakes(mistakes) => mistakes.iter().map(Mistake::to_string).collect(),
        other => panic!("{other:?}\n{json}"),
    }
}

#[test]
fn the_reader_answers_as_the_reference_reader_did() {
    for case in cases() {
        let text = case["recipe"].as_str().unwrap();
        let answer = match read(text.as_bytes()) {
            Reading::Recipe(recipe) => {
                let written = write(&recipe);
                assert_eq!(opened(&written), *recipe, "{}", case["title"]);
                assert_eq!(write(&opened(&written)), written, "{}", case["title"]);
                "ok"
            }
            Reading::NeedsNewer { .. } => "needs newer",
            Reading::Mistakes(_) => "mistake",
        };
        assert_eq!(answer, case["state"], "{}: {:?}", case["title"], read(text.as_bytes()));
    }
}

#[test]
fn a_mistake_is_named_with_its_place() {
    let good: Json = serde_json::from_str(&recipe_text("examples/sumi")).unwrap();
    let wrong = |pointer: &str, value: Json| {
        let mut recipe = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        match recipe.pointer_mut(parent).unwrap() {
            Json::Object(members) => { members.insert(key.into(), value); }
            Json::Array(items) => items[key.parse::<usize>().unwrap()] = value,
            _ => unreachable!(),
        }
        mistakes(&recipe)
    };
    for (pointer, value, mistake) in [
        ("/parts/0/settings/flow", json!(1.2), "$.parts[0].settings.flow: 1.2 is not from 0 to 1"),
        ("/parts/0/settings/flow", json!("1"), "$.parts[0].settings.flow: is not a number"),
        ("/parts/0/settings/count", json!(2.5), "$.parts[0].settings.count: 2.5 is not a whole number"),
        ("/parts/0/settings/attack", json!(1), "$.parts[0].settings: has unknown `attack`"),
        ("/parts/0/settings/grain_mode", json!("height"), "$.parts[0].settings.grain_fill_gaps: `grain_fill_gaps` needs `grain_mode` `contact`"),
        ("/parts/0/settings/overlap", json!("wet"), "$.parts[0].settings.overlap: \"wet\" is not one of the words here"),
        ("/parts/0/engine", json!("bristle"), "$.parts[0].engine: \"bristle\" is not one of the words here"),
        ("/parts/0/tip/shape", json!("rectangle"), "$.parts[0].tip.shape: \"rectangle\" is not one of the words here"),
        ("/parts/0/rules/0/target", json!("opacity"), "$.parts[0].rules[0].target: \"opacity\" is not one of the words here"),
        ("/parts/0/rules/0/by", json!("time"), "$.parts[0].rules[0].by: \"time\" is not one of the words here"),
        ("/parts/0/rules/0/in", json!([0.5, 0.5]), "is less than 0.000001 wide"),
        ("/parts/0/rules/0/out", json!([0, 32769]), "rules[0].out[1]: 32769 is not from -32768 to 32768"),
        ("/parts/0/rules/0/curve", json!([[0, 0], [0.5, 1], [0.5, 0], [1, 1]]), "x must rise from 0 to 1"),
        ("/parts/0/tip/images/0/when", json!({"stamp": [1.25, 1.75]}), "when.stamp: never holds"),
        ("/tool", json!("clone"), "$.tool: needs `engine` `retouch`"),
        ("/name", json!(""), "$.name: `` has the wrong form"),
        ("/id", json!("sumi"), "$.id: `sumi` has the wrong form"),
        ("/note", json!(1), "$: has unknown `note`"),
    ] {
        let found = wrong(pointer, value);
        assert!(found.iter().any(|found| found.contains(mistake)), "{mistake}\n{found:?}");
    }
    for refused in ["{\"format\":\"capy.brush\",\"format\":\"capy.brush\"}", "[]", "{}", "{\"format\":\"capy.brush\",\"version\":0}"] {
        assert!(matches!(read(refused.as_bytes()), Reading::Mistakes(_)), "{refused}");
    }
}

fn with_rules(engine: &str, settings: Json, rules: &[Json]) -> (Recipe, BrushSnapshot) {
    let recipe = opened(&json!({"format": "capy.brush", "version": 1, "id": "0123456789abcdef0123456789abcdef", "name": "Rules", "tool": if engine == "liquify" { "liquify" } else { "brush" },
        "parts": [{"id": "main", "engine": engine, "tip": {"shape": "round"}, "settings": settings, "rules": rules}]}).to_string());
    let brush = compile(&recipe, &|_, name| Some(name.into())).unwrap().brush;
    (recipe, brush)
}

#[test]
fn a_rule_on_charge_means_the_same_whatever_its_numbers_are() {
    let rule = |how: &str, value: f64| json!({"id": how, "target": "charge", "how": how, "value": value});
    let charge = |brush: &BrushSnapshot| f64::from(brush.target_range(BrushTarget::Deposit).1 * (0.15 + 0.85 * brush.wet_mix.attack));
    for (others, expected) in [(vec![], 0.075), (vec![rule("add", 0.2)], 0.275), (vec![rule("add", 0.2), rule("replace", 0.6)], 0.29)] {
        for factor in [0.15, 0.150000001] {
            let (recipe, brush) = with_rules("stamp", json!({"charge": 0.5}), &[vec![rule("multiply", factor)], others.clone()].concat());
            let again = from_snapshot(&brush, &recipe.id, &recipe.name, recipe.tool, &|asset| asset.0.to_string());
            assert!(again.left_out.is_empty(), "{:?}", again.left_out);
            for brush in [&brush, &compile(&opened(&write(&again.recipe)), &|_, name| Some(name.into())).unwrap().brush] {
                assert!((charge(brush) - expected).abs() < 1e-6, "{factor} {others:?} {}", charge(brush));
            }
        }
    }
}

#[test]
fn a_rule_becomes_a_setting_only_where_the_setting_paints_the_same() {
    let attack = json!({"id": "a", "target": "charge", "how": "multiply", "value": 0.15});
    let press = json!({"id": "a", "target": "strength", "how": "multiply", "by": "pressure", "in": [0, 1], "out": [0.6, 1]});
    let hue = json!({"id": "a", "target": "hue_shift", "how": "add", "by": "stroke_random", "in": [0, 1], "out": [-0.1, 0.1]});
    type IsSet = fn(&BrushSnapshot) -> bool;
    let places: [(&str, &Json, IsSet); 3] = [
        ("stamp", &attack, |b| b.wet_mix.attack == 0.0), ("liquify", &press, |b| b.deform.pressure == 0.4), ("stamp", &hue, |b| b.color_dynamics.stroke_hue_jitter == 0.1),
    ];
    for (place, how, value, same) in [
        (0, "multiply", 0.5, true), (0, "multiply", 3.0, false), (0, "add", 0.2, false), (0, "replace", 0.5, true),
        (1, "multiply", 3.0, true), (1, "add", 0.2, true), (1, "replace", 0.5, false),
        (2, "multiply", 3.0, true), (2, "add", 0.5, true), (2, "add", 1.5, false), (2, "replace", 0.5, true),
    ] {
        let (engine, rule, is_set) = places[place];
        let other = json!({"id": "b", "target": rule["target"], "how": how, "value": value});
        let settings = if engine == "liquify" { json!({}) } else { json!({"charge": 0.5}) };
        assert_eq!(is_set(&with_rules(engine, settings, &[rule.clone(), other]).1), same, "{rule} {how} {value}");
    }
    let (recipe, mut brush) = with_rules("stamp", json!({"charge": 0.5}), &[json!({"id": "b", "target": "charge", "how": "add", "value": 0.2})]);
    brush.wet_mix.attack = 0.0;
    assert_eq!(from_snapshot(&brush, &recipe.id, &recipe.name, recipe.tool, &|asset| asset.0.to_string()).left_out, ["attack comes after an addition"]);
}

#[test]
fn points_of_a_pressure_curve_are_apart_for_the_reader_if_they_are_for_the_brush() {
    let mut json: Json = serde_json::from_str(&recipe_text("random procreate 3")).unwrap();
    let mut opens = |left: f64, right: f64| {
        json["parts"][0]["procreate"]["curves"] = json!({"flow": [[0, 0], [left, 0.3], [right, 0.9], [1, 1]]});
        match read(json.to_string().as_bytes()) {
            Reading::Recipe(recipe) => {
                let brush = compile(&recipe, &|_, name| Some(name.into())).unwrap_or_else(|why| panic!("{left} {right} {why:?}")).brush;
                let again = from_snapshot(&brush, &recipe.id, &recipe.name, recipe.tool, &|asset| asset.0.to_string()).recipe;
                assert_eq!(opened(&write(&again)).main.curves, recipe.main.curves);
                true
            }
            Reading::Mistakes(mistakes) => { assert!(mistakes[0].to_string().ends_with("curves.flow: x must rise by at least 0.000001 in 32 bits"), "{mistakes:?}"); false }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!([opens(0.500001, 0.500002), opens(0.6, 0.600001)], [true, false]);
    for left in (1..500).map(|i| f64::from(i) / 500.0) {
        let right = (left * 1e6 + 1.0).round() / 1e6;
        assert_eq!(opens(left, right), right as f32 - left as f32 >= 1e-6, "{left} {right}");
    }
}

#[test]
fn the_second_brush_refuses_what_belongs_to_the_main_one() {
    let mut pair: Json = serde_json::from_str(&recipe_text("examples/pair")).unwrap();
    for setting in table::settings().filter_map(|s| s.on(Engine::Stamp)) {
        let Some(reason) = setting.main_only else { continue };
        pair["version"] = json!(setting.version);
        pair["parts"][1]["settings"][setting.id] = json!(1);
        let expected = format!("$.parts[1].settings.{}: is set on the main brush only: {}", setting.id, reason.why());
        assert!(mistakes(&pair).contains(&expected), "{expected}");
        pair["parts"][1]["settings"].as_object_mut().unwrap().remove(setting.id);
    }
    pair["version"] = json!(1);
    pair["parts"][1]["combine"] = json!("linear_height");
    assert_eq!(mistakes(&pair), ["$.parts[1].combine: \"linear_height\" is not one of the words here"]);
    pair["parts"][1]["combine"] = json!("wash");
    let mut recipe = opened(&pair.to_string());
    let second = recipe.second.as_ref().unwrap();
    assert_eq!((second.combine, second.strength), (Join::Wash, pair["parts"][1]["strength"].as_f64().unwrap_or(1.0)));
    recipe.second.as_mut().unwrap().part.settings.insert("over_paint", table::Value::Number(0.5));
    let compiled = compile(&recipe, &|_, name| Some(name.into())).unwrap().brush;
    assert_eq!(compiled.second_brush.unwrap().brush.wet_mix.over_paint, 0.0);
}

#[test]
fn the_second_brush_takes_its_size_from_the_main_one() {
    let mut pair = opened(&recipe_text("examples/pair"));
    let mut size = |main: f64, ratio: f64, offset: f64| {
        pair.main.settings.insert("size", Value::Number(main));
        let second = pair.second.as_mut().unwrap();
        (second.size_ratio, second.size_offset_px) = (ratio, offset);
        compile(&pair, &|_, name| Some(name.into())).unwrap().brush.second_brush.unwrap().brush.diameter
    };
    assert_eq!([size(20.0, 1.0, 0.0), size(20.0, 1.5, -4.0), size(20.0, 0.0, 7.0), size(20.0, 0.0, 0.0)], [20.0, 26.0, 7.0, 0.01]);
    assert_eq!([size(20000.0, 100.0, 0.0), size(327.6801, 100.0, -32768.0)], [32768.0, 0.01]);
    assert_eq!(size(327.7824, 100.0, -32768.0), 10.24);
    pair.main.settings.insert("size", Value::Number(327.6801));
    let second = pair.second.as_mut().unwrap();
    (second.size_ratio, second.size_offset_px) = (100.0, -32768.0);
    let mut compiled = compile(&pair, &|_, name| Some(name.into())).unwrap().brush;
    assert_eq!(compiled.second_brush.as_ref().unwrap().resolved_brush(&compiled).diameter, 0.01);
    compiled.diameter = 328.0;
    assert_eq!(compiled.second_brush.as_ref().unwrap().resolved_brush(&compiled).diameter, 32.0);
}

#[test]
fn a_newer_brush_is_kept_with_its_name_and_images() {
    let mut newer: Json = serde_json::from_str(&recipe_text("examples/pair")).unwrap();
    newer["version"] = json!(KNOWN_VERSION + 1);
    newer["name"] = json!("Later");
    newer["parts"] = json!([{"later": [{"image": "a"}]}, {"image": "b"}]);
    newer["info"] = json!({"image": "c"});
    newer["source"] = json!({"values": {"image": "d"}, "images": [{"image": "e"}]});
    let images = ["a", "b", "e"].map(String::from).into();
    assert_eq!(read(newer.to_string().as_bytes()), Reading::NeedsNewer { name: Some("Later".into()), images });
}

#[test]
fn corner_sharpness_raises_recipe_version_only_above_zero() {
    let base = crate::default_brush(crate::DefaultBrushPreset::GPen);
    let zero_recipe = from_snapshot(&base, &"0".repeat(32), "G-Pen", Tool::Pen, &|asset| asset.0.to_string()).recipe;
    let zero_text = write(&zero_recipe);
    let zero_json: Json = serde_json::from_str(&zero_text).unwrap();
    assert_eq!(zero_json["version"], json!(1));
    assert!(zero_json["parts"][0]["settings"].get("corner_sharpness").is_none());
    let from_v1 = compile(&opened(&zero_text), &|_, name| Some(name.into())).unwrap().brush;
    assert_eq!(from_v1.corner_sharpness, 0.0);

    let mut sharp = base.clone();
    sharp.corner_sharpness = 0.75;
    let sharp_recipe = from_snapshot(&sharp, &"0".repeat(32), "G-Pen", Tool::Pen, &|asset| asset.0.to_string()).recipe;
    let sharp_text = write(&sharp_recipe);
    let sharp_json: Json = serde_json::from_str(&sharp_text).unwrap();
    assert_eq!(sharp_json["version"], json!(2));
    assert_eq!(sharp_json["parts"][0]["settings"]["corner_sharpness"], json!(0.75));
    let from_v2 = compile(&opened(&sharp_text), &|_, name| Some(name.into())).unwrap().brush;
    assert_eq!(from_v2.corner_sharpness, 0.75);

    let mut v1_with_v2 = sharp_json.clone();
    v1_with_v2["version"] = json!(1);
    assert!(matches!(read(v1_with_v2.to_string().as_bytes()), Reading::Mistakes(_)));
    v1_with_v2["parts"][0]["settings"]["corner_sharpness"] = json!(0);
    assert!(matches!(read(v1_with_v2.to_string().as_bytes()), Reading::Mistakes(_)));

    let mut oval = base.clone();
    oval.corner_sharpness = 0.5;
    oval.aspect = 0.6;
    let mut rect = base.clone();
    rect.corner_sharpness = 0.5;
    rect.contact.as_mut().unwrap().rectangular = true;
    let mut pictured = crate::default_brush(crate::DefaultBrushPreset::Sumi);
    pictured.corner_sharpness = 0.5;
    let hex_name = "0".repeat(64);
    for (label, candidate) in [("oval", oval), ("rectangular", rect), ("image_tip", pictured)] {
        let converted = from_snapshot(&candidate, &"0".repeat(32), label, Tool::Brush, &|_| hex_name.clone());
        let text = write(&converted.recipe);
        let written: Json = serde_json::from_str(&text).unwrap();
        let kept = written["parts"][0]["settings"].get("corner_sharpness").is_some();
        assert_eq!(written["version"], json!(if kept { 2 } else { 1 }), "{label}: {text}");
        let reopened = opened(&text);
        let compiled = compile(&reopened, &|_, name| Some(name.into())).unwrap().brush;
        assert_eq!(compiled.corner_sharpness, if kept { 0.5 } else { 0.0 }, "{label}");
    }

    sharp.corner_sharpness = 0.0;
    let back_to_zero = from_snapshot(&sharp, &"0".repeat(32), "G-Pen", Tool::Pen, &|asset| asset.0.to_string()).recipe;
    assert_eq!(write(&back_to_zero), zero_text);
}

#[test]
fn linear_height_join_needs_version_2_and_leaves_wash_at_version_1() {
    let mut pair: Json = serde_json::from_str(&recipe_text("examples/pair")).unwrap();
    pair["version"] = json!(1);
    pair["parts"][1]["combine"] = json!("wash");
    let wash = opened(&pair.to_string());
    let wash_json: Json = serde_json::from_str(&write(&wash)).unwrap();
    assert_eq!((&wash_json["version"], &wash_json["parts"][1]["combine"]), (&json!(1), &json!("wash")));

    for word in ["linear_height", "linear_light"] {
        pair["version"] = json!(1);
        pair["parts"][1]["combine"] = json!(word);
        assert_eq!(mistakes(&pair), [format!("$.parts[1].combine: \"{word}\" is not one of the words here")]);

        pair["version"] = json!(2);
        let recipe = opened(&pair.to_string());
        let written = write(&recipe);
        let written_json: Json = serde_json::from_str(&written).unwrap();
        assert_eq!((&written_json["version"], &written_json["parts"][1]["combine"]), (&json!(2), &json!(word)));
        assert_eq!(opened(&written), recipe);
    }
}

#[test]
fn the_same_recipe_is_the_same_text_however_it_was_written() {
    let written = r#"{"version":1.0,"format":"capy.brush","tool":"brush","name":"A","id":"00000000000000000000000000000000","parts":[
        {"tip":{"shape":"round"},"settings":{"flow":0.50,"count":1,"size":2e1},"engine":"stamp","id":"main","rules":[
        {"id":"b","target":"flow","how":"multiply","by":"pressure","out":[0,1],"in":[0,1],"curve":[[0,0],[1,1]]},
        {"id":"a","target":"size","how":"multiply","value":0.5}]}]}"#;
    let text = concat!(
        r#"{"format":"capy.brush","version":1,"id":"00000000000000000000000000000000","name":"A","tool":"brush","parts":["#,
        r#"{"id":"main","engine":"stamp","settings":{"flow":0.5,"size":20},"tip":{"shape":"round"},"rules":["#,
        r#"{"id":"a","target":"size","how":"multiply","value":0.5},{"id":"b","target":"flow","how":"multiply","by":"pressure","out":[0,1]}]}]}"#,
    );
    assert_eq!(write(&opened(written)), text);
    assert_eq!(write(&opened(text)), text);
}

#[test]
fn a_brush_mixes_paint_only_when_the_recipe_says_so() {
    let mut recipe = opened(&recipe_text("examples/pair"));
    let mut mixes = |id: &'static str, v: Value| {
        recipe.main.settings.insert(id, v);
        compile(&recipe, &|_, name| Some(name.into())).unwrap().brush.mixes_stamp_paint()
    };
    for id in table::MIXING {
        let (still, active) = if table::setting_on(Engine::Stamp, id).unwrap().kind() == table::Kind::Switch {
            (Value::Switch(false), Value::Switch(true))
        } else {
            (Value::Number(if id == "charge" { 1.0 } else { 0.0 }), Value::Number(0.4))
        };
        assert_eq!([mixes(id, still), mixes(id, active), mixes(id, still)], [false, true, false], "{id}");
    }
}

#[test]
fn a_rule_or_a_second_color_makes_a_brush_mix_paint() {
    let mut recipe = opened(&recipe_text("examples/pair"));
    let mix = |recipe: &Recipe| compile(recipe, &|_, name| Some(name.into())).unwrap().brush.wet_mix;
    assert!(!mix(&recipe).is_active());
    for target in ["charge", "dilution", "pull"] {
        recipe.main.rules = vec![Rule { id: "wet".into(), target, how: How::Add, effect: Effect::Value(0.25), when: When::new(), scale: None }];
        assert!(mix(&recipe).driven, "{target}");
    }
    recipe.main.rules.clear();
    recipe.main.tip.second_color = Some(TipColor { image: "a".repeat(64), strength: 0.5 });
    assert!(mix(&recipe).driven);
}

#[test]
fn every_brush_that_can_be_read_can_be_painted() {
    for case in cases().filter(|case| case["state"] == "ok") {
        let recipe = opened(case["recipe"].as_str().unwrap());
        let painted = compile(&recipe, &|_, name| Some(name.into())).unwrap_or_else(|refused| panic!("{}: {refused:?}", case["title"]));
        painted.brush.validate().unwrap();
    }
    let missing = compile(&opened(&recipe_text("examples/pair")), &|_, _| None).unwrap_err();
    assert!(missing.iter().all(|mistake| mistake.why.ends_with("is missing")), "{missing:?}");
}

#[test]
fn sizes_and_curve_steps_stay_in_the_file_as_they_were_written() {
    for v in [0.1, 1.0 / 3.0, 5e-324, 1.7976931348623157e308, 9007199254740991.0, 123456789012345680.0, -0.0] {
        let mut recipe = opened(&recipe_text("examples/pair"));
        recipe.main.rules = vec![Rule { id: "r".into(), target: "size", how: How::Multiply, effect: Effect::Driven(Response { by: Input::SpeedPx, range: [v, 1e6], curve: None }, [1.0, 2.0]), when: When::new(), scale: None }];
        let text = write(&recipe);
        let json: Json = serde_json::from_str(&text).unwrap();
        assert_eq!(json["parts"][0]["rules"][0]["in"][0].as_f64().unwrap(), v, "{text}");
    }
}

#[test]
fn a_second_color_on_the_tip_counts_as_its_picture() {
    let mut brush = json!({"format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "A", "tool": "brush", "parts": [{
        "id": "main", "engine": "stamp", "settings": {"angle": 30, "flip_x": 0.5},
        "tip": {"shape": "round", "second_color": {"image": "a".repeat(64), "strength": 0.5}}}]});
    let shape = compile(&opened(&brush.to_string()), &|_, name| Some(name.into())).unwrap().brush;
    assert_eq!((shape.angle_radians, shape.shape.flip_x_probability), (30_f32.to_radians(), 0.5));
    brush["tool"] = json!("eraser");
    assert!(mistakes(&brush).contains(&"$.parts[0].tip.second_color: needs a `tool` other than `eraser`".into()));
}

#[test]
fn a_blend_or_filter_tip_holds_one_image() {
    let brush = |engine: &str, images: usize| json!({"format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "A", "tool": "blend", "parts": [{
        "id": "main", "engine": engine, "settings": {}, "tip": {"shape": "images", "images": (0..images).map(|i| json!({
            "id": format!("i{i}"), "image": i.to_string().repeat(64), "when": {"stamp": [2, null]}, "rules": [{"id": "big", "target": "size", "how": "multiply", "value": 2}],
        })).collect::<Vec<_>>()}}]});
    for engine in ["blend", "filter"] {
        let one = compile(&opened(&brush(engine, 1).to_string()), &|_, name| Some(name.into())).unwrap().brush;
        assert_eq!((one.tip_images[0].when.len(), one.tip_images[0].rules.len()), (1, 1));
        assert_eq!(mistakes(&brush(engine, 2)), ["$.parts[0].tip.images: has 2 items, not 1 to 1"]);
    }
}

#[test]
fn a_brush_has_room_for_all_its_rules_beside_its_sliders() {
    use table::{Field, PART_RULES};
    let amounts = table::procreate_settings().filter(|s| matches!(s.field, Field::Amount(..))).count();
    for engine in Engine::ALL {
        let sliders = table::settings().filter_map(|s| s.on(*engine)).filter(|s| s.target.is_some() && (matches!(s.field, Field::Slot) || s.id.starts_with("scatter_"))).count();
        let imported = if *engine == Engine::Procreate { amounts } else { 0 };
        assert!(PART_RULES + sliders + imported <= crate::MAX_BRUSH_MAPPINGS, "{engine:?}: {sliders} sliders, {imported} amounts");
    }
}

#[test]
fn a_scatter_brush_says_how_its_colors_mix() {
    let brush = |kind: &str| json!({"format": "capy.brush", "version": 1, "id": "0".repeat(32), "name": "A", "tool": "blend", "parts": [{
        "id": "main", "engine": "filter", "settings": {"filter_kind": kind, "color_mixing": "classic"}, "tip": {"shape": "round"}}]});
    let compiled = compile(&opened(&brush("scatter").to_string()), &|_, _| None).unwrap();
    assert_eq!(compiled.brush.wet_mix.mix_space, crate::ColorMixSpace::Classic);
    assert_eq!(mistakes(&brush("dither")), ["$.parts[0].settings.color_mixing: `color_mixing` needs `filter_kind` other than `dither`"]);
}

#[test]
fn the_four_hand_pair_fixtures_read_write_and_compile_cleanly() {
    for (name, text) in [
        ("ink", include_str!("../../../../layer-engine/tests/fixtures/ink.json")),
        ("pastel", include_str!("../../../../layer-engine/tests/fixtures/pastel.json")),
        ("dual-complete", include_str!("../../../../layer-engine/tests/fixtures/dual-complete.json")),
        ("two-colors-and-second", include_str!("../../../../layer-engine/tests/fixtures/two-colors-and-second.json")),
    ] {
        let recipe = opened(text);
        let written = write(&recipe);
        assert_eq!(opened(&written), recipe, "{name}");
        let compiled = compile(&recipe, &|_, image| Some(image.into())).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        compiled.brush.validate().unwrap();
        let second = compiled.brush.second_brush.as_ref().expect(name);
        assert!(second.join.is_active(), "{name}");
        assert_ne!(second.brush.seed, compiled.brush.seed, "{name}");
    }
}

#[test]
fn classic_second_color_mix_is_a_version_2_stamp_word_that_edits_keep() {
    let convert = |b: &BrushSnapshot| from_snapshot(b, &"0".repeat(32), "Grass", Tool::Brush, &|a| a.0.to_string()).recipe;
    let mut brush = crate::default_brush(crate::DefaultBrushPreset::Paintbrush);
    brush.color_dynamics.stamp_secondary_jitter = 0.15;
    let plain: Json = serde_json::from_str(&write(&convert(&brush))).unwrap();
    assert_eq!(plain["version"], json!(1));
    assert!(plain["parts"][0]["settings"].get("classic_second_color_mix").is_none());

    brush.color_dynamics.classic_second_color_mix = true;
    let recipe = convert(&brush);
    let mut written: Json = serde_json::from_str(&write(&recipe)).unwrap();
    assert_eq!((&written["version"], &written["parts"][0]["settings"]["classic_second_color_mix"]), (&json!(2), &json!(true)));
    let compiled = compile(&opened(&written.to_string()), &|_, name| Some(name.into())).unwrap().brush;
    assert!(compiled.color_dynamics.classic_second_color_mix);

    let mut edited = compiled.clone();
    edited.diameter = 48.0;
    edited.color_dynamics.stamp_secondary_jitter = 0.0;
    let kept = updated(&recipe, &compiled, &edited, &|a| a.0.to_string()).recipe;
    assert_eq!(kept.main.settings.get("classic_second_color_mix"), Some(&Value::Switch(true)));

    written["version"] = json!(1);
    assert!(matches!(read(written.to_string().as_bytes()), Reading::Mistakes(_)));
    for engine in Engine::ALL.iter().filter(|engine| **engine != Engine::Stamp) {
        assert!(table::setting_on(*engine, "classic_second_color_mix").is_none(), "{engine:?}");
    }
}

#[test]
fn size_on_screen_and_hard_ink_need_version_2_and_defaults_are_left_out() {
    let written = |b: &BrushSnapshot| -> Json {
        serde_json::from_str(&write(&from_snapshot(b, &"0".repeat(32), "Pen", Tool::Brush, &|a| a.0.to_string()).recipe)).unwrap()
    };
    let screen = Arc::new(BrushOptions { screen_size: true, ..Default::default() });
    for (preset, hard_version) in [(DefaultBrushPreset::GPen, 2), (DefaultBrushPreset::Paintbrush, 1)] {
        let brush = crate::default_brush(preset);
        let hard = BrushSnapshot { rendering: crate::BrushRendering { anti_aliasing: false, ..brush.rendering }, ..brush.clone() };
        let on_screen = BrushSnapshot { options: Some(screen.clone()), ..brush.clone() };
        let plain = written(&brush);
        assert!(["anti_aliasing", "anti_aliasing_strength", "screen_size"].iter().all(|id| plain["parts"][0]["settings"].get(id).is_none()), "{preset:?}");
        let expected = plain["version"].as_u64().unwrap();
        let strong = BrushSnapshot { rendering: crate::BrushRendering { anti_aliasing_strength: crate::AntiAliasingStrength::Strong, ..brush.rendering }, ..brush.clone() };
        let mut contrary = written(&strong);
        contrary["parts"][0]["settings"]["anti_aliasing"] = json!(false);
        assert!(matches!(read(contrary.to_string().as_bytes()), Reading::Mistakes(_)), "{preset:?}");
        for (id, edited, version) in [("anti_aliasing", hard, hard_version), ("anti_aliasing_strength", strong, 2), ("screen_size", on_screen, 2)] {
            let mut saved = written(&edited);
            assert_eq!(saved["version"], json!(expected.max(version)), "{preset:?} {id}");
            let compiled = compile(&opened(&saved.to_string()), &|_, name| Some(name.into())).unwrap().brush;
            assert_eq!((compiled.rendering, &compiled.options), (edited.rendering, &edited.options), "{preset:?} {id}");
            saved["version"] = json!(1);
            assert_eq!(matches!(read(saved.to_string().as_bytes()), Reading::Mistakes(_)), version > 1 || expected > 1, "{preset:?} {id}");
        }
    }
}

#[test]
fn mix_as_one_uses_version_2_hides_separate_mixing_and_survives_edits() {
    let base = crate::default_brush(crate::DefaultBrushPreset::Paintbrush);
    let plain_text = write(&from_snapshot(&base, &"0".repeat(32), "Plain", Tool::Brush, &|a| a.0.to_string()).recipe);
    let plain_json: Json = serde_json::from_str(&plain_text).unwrap();
    assert_eq!(plain_json["version"], json!(1));
    assert!(plain_json["parts"][0]["settings"].get("mix_as_one").is_none());

    let mut one = base.clone();
    one.wet_mix = crate::BrushWetMix {
        charge: 0.0,
        dilution: 0.4,
        pull: 0.5,
        over_paint: 0.3,
        blur: 0.25,
        average: 0.8,
        transparency: crate::WetTransparency::Smear,
        mix_space: crate::ColorMixSpace::Classic,
        mix_as_one: true,
        ..Default::default()
    };
    let recipe = from_snapshot(&one, &"0".repeat(32), "One", Tool::Brush, &|a| a.0.to_string()).recipe;
    let text = write(&recipe);
    let written: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(written["version"], json!(2));
    assert_eq!(written["parts"][0]["settings"]["mix_as_one"], json!(true));
    assert_eq!(written["parts"][0]["settings"]["charge"], json!(0));
    assert_eq!(written["parts"][0]["settings"]["dilution"], json!(0.4));
    for hidden in ["over_paint", "blur", "average_pickup", "wet_transparency"] {
        assert!(written["parts"][0]["settings"].get(hidden).is_none(), "{hidden} should be omitted");
    }
    let compiled = compile(&opened(&text), &|_, name| Some(name.into())).unwrap().brush;
    assert!(compiled.wet_mix.mix_as_one && compiled.mixes_stamp_paint());
    assert_eq!((compiled.wet_mix.charge, compiled.wet_mix.dilution, compiled.wet_mix.pull), (0.0, 0.4, 0.5));
    assert_eq!((compiled.wet_mix.over_paint, compiled.wet_mix.blur, compiled.wet_mix.average, compiled.wet_mix.transparency), (0.0, 0.0, 0.0, crate::WetTransparency::Fill));

    let mut v1 = written.clone();
    v1["version"] = json!(1);
    assert!(matches!(read(v1.to_string().as_bytes()), Reading::Mistakes(_)));
    let Reading::Recipe(forgiven_v1) = read_saved(v1.to_string().as_bytes(), "One") else { panic!() };
    assert!(!compile(&forgiven_v1, &|_, name| Some(name.into())).unwrap().brush.wet_mix.mix_as_one);

    for (key, value) in [("over_paint", json!(0.3)), ("blur", json!(0.2)), ("average_pickup", json!(0.5)), ("wet_transparency", json!("smear"))] {
        let mut mixed = written.clone();
        mixed["parts"][0]["settings"][key] = value;
        assert!(matches!(read(mixed.to_string().as_bytes()), Reading::Mistakes(_)), "{key}");
        let Reading::Recipe(repaired) = read_saved(mixed.to_string().as_bytes(), "One") else { panic!("{key}") };
        assert_eq!(repaired.main.settings.get("mix_as_one"), Some(&Value::Switch(true)), "{key}");
        assert!(!repaired.main.settings.contains_key(key), "{key}");
    }

    let mut edited = compiled.clone();
    edited.diameter = 48.0;
    edited.wet_mix.pull = 0.75;
    let updated_recipe = updated(&recipe, &compiled, &edited, &|a| a.0.to_string()).recipe;
    assert_eq!(updated_recipe.main.settings.get("mix_as_one"), Some(&Value::Switch(true)));
    assert_eq!(updated_recipe.main.settings.get("dilution"), Some(&Value::Number(0.4)));
    assert_eq!(updated_recipe.main.settings.get("size"), Some(&Value::Number(48.0)));

    let mut snap_json = serde_json::to_value(&compiled).unwrap();
    let reopened_snap: BrushSnapshot = serde_json::from_value(snap_json.clone()).unwrap();
    assert!(reopened_snap.wet_mix.mix_as_one);
    snap_json["wet_mix"].as_object_mut().unwrap().remove("mix_as_one");
    let beta_snap: BrushSnapshot = serde_json::from_value(snap_json).unwrap();
    assert!(!beta_snap.wet_mix.mix_as_one);
}
