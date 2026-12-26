use super::cases::{opened, recipe_text};
use super::*;
use crate::{AssetId, BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushSnapshot, BrushTarget, BrushTip, DefaultBrushPreset, default_brush};

fn picture(asset: &AssetId) -> String { built_in_picture_name(&asset.0).map_or_else(|| asset.0.to_string(), str::to_owned) }

fn sumi() -> (Recipe, BrushSnapshot) { (opened(&recipe_text("examples/sumi")), default_brush(DefaultBrushPreset::Sumi)) }

fn changed(change: impl FnOnce(&mut BrushSnapshot)) -> (Recipe, Recipe) {
    let (recipe, old) = sumi();
    let mut new = old.clone();
    change(&mut new);
    let made = updated(&recipe, &old, &new, &picture);
    assert_eq!(made.left_out, [""; 0]);
    assert_eq!(opened(&write(&made.recipe)), made.recipe);
    (recipe, made.recipe)
}

fn mapping(brush: &mut BrushSnapshot, target: BrushTarget, sensor: BrushSensor, change: impl FnOnce(&mut Vec<BrushMapping>, usize)) {
    let mut mappings = brush.mappings.to_vec();
    let first = mappings.iter().position(|m| (m.target, m.sensor) == (target, sensor)).unwrap();
    change(&mut mappings, first);
    brush.mappings = mappings.into();
}

fn rule<'a>(recipe: &'a mut Recipe, id: &str) -> &'a mut Rule { recipe.main.rules.iter_mut().find(|rule| rule.id == id).unwrap() }

#[test]
fn an_unchanged_copy_of_sumi_is_sumis_own_recipe() {
    let (own, copy) = changed(|_| {});
    assert_eq!(own, copy);
}

#[test]
fn a_changed_setting_leaves_sumis_rules_and_images_alone() {
    let (mut own, copy) = changed(|brush| { brush.diameter = 90.0; brush.spacing = 0.05; brush.wet_mix.pull = 0.3; });
    own.main.settings.extend([("size", table::Value::Number(90.0)), ("spacing", table::Value::Number(0.05)), ("pull", table::Value::Number(0.3))]);
    assert_eq!(own, copy);
}

#[test]
fn a_changed_curve_goes_onto_the_rule_with_the_same_setting_and_input() {
    let half = BrushCurve { samples: BrushCurve::LINEAR.samples.map(|sample| sample / 2.0) };
    let (mut own, copy) = changed(|brush| mapping(brush, BrushTarget::Diameter, BrushSensor::Pressure, |mappings, at| mappings[at].curve = half));
    let Effect::Driven(response, _) = &mut rule(&mut own, "press-width").effect else { panic!() };
    response.curve = Some(Curve { points: vec![[0.0, 0.0], [1.0, 0.5]], straight: true });
    assert_eq!(own, copy);
}

#[test]
fn rules_that_sumi_says_differently_are_changed_removed_and_added() {
    let (mut own, copy) = changed(|brush| {
        mapping(brush, BrushTarget::GrainFillGaps, BrushSensor::Pressure, |mappings, at| {
            mappings[at] = BrushMapping { combine: BrushCombine::Multiply, output_scale: 0.5, output_bias: 0.5, ..mappings[at].clone() };
        });
        mapping(brush, BrushTarget::GrainTextureWidth, BrushSensor::Pressure, |mappings, at| { mappings.remove(at); });
        mapping(brush, BrushTarget::Flow, BrushSensor::Pressure, |mappings, at| mappings.push(BrushMapping { sensor: BrushSensor::Random, input_max: 1.0, ..mappings[at].clone() }));
    });
    let Effect::Driven(_, out) = &mut rule(&mut own, "press-fill").effect else { panic!() };
    *out = [0.5, 1.0];
    own.main.rules.retain(|rule| rule.id != "press-hairs");
    let light_touch = rule(&mut own, "light-touch").clone();
    let added = copy.main.rules.iter().find(|rule| rule.id == "random-flow").unwrap();
    assert_eq!((added.target, added.how, added.by()), (light_touch.target, light_touch.how, Some(Input::Random)));
    own.main.rules.push(added.clone());
    assert_eq!(own.canonical(), copy);
}

#[test]
fn a_changed_tip_replaces_all_images_and_their_rules() {
    let tip = BrushTip::Mask(AssetId::from("builtin:brush-tip/dry-ink-sweep-v1"));
    let (mut own, copy) = changed(|brush| brush.tip = tip.clone());
    let image = TipImage { id: "tip".into(), image: picture(&tip.assets()[0]), when: When::new(), weight: None, rules: Vec::new() };
    assert!(own.main.tip.images.iter().any(|image| !image.rules.is_empty()));
    own.main.tip = Tip { shape: Shape::Images, order: None, images: vec![image], second_color: own.main.tip.second_color.take() };
    assert_eq!(own, copy);
}

#[test]
fn a_second_brush_keeps_its_part_id_rules_and_image_conditions_across_updates() {
    let recipe = opened(include_str!("../../../../layer-engine/tests/fixtures/dual-complete.json"));
    let before = compile(&recipe, &|_, name| Some(AssetId::from(name))).unwrap().brush;

    let mut edited = before.clone();
    edited.diameter = 64.0;
    edited.second_brush.as_mut().unwrap().strength = 0.45;
    edited.second_brush.as_mut().unwrap().brush.spacing = 0.35;
    let made = updated(&recipe, &before, &edited, &|asset| asset.0.to_string());
    assert_eq!(made.left_out, [""; 0]);
    assert_eq!(opened(&write(&made.recipe)), made.recipe);
    let second = made.recipe.second.as_ref().unwrap();
    let orig_second = recipe.second.as_ref().unwrap();
    assert_eq!(second.part.id, orig_second.part.id);
    assert_eq!(second.combine, orig_second.combine);
    assert_eq!(second.strength, 0.45);
    assert_eq!(second.size_ratio, orig_second.size_ratio);
    assert_eq!(second.size_offset_px, orig_second.size_offset_px);
    assert_eq!(second.part.rules, orig_second.part.rules);
    assert_eq!(second.part.tip, orig_second.part.tip);
    assert_eq!(second.part.settings.get("spacing"), Some(&table::Value::Number(0.35)));
    assert_eq!(made.recipe.main.settings.get("size"), Some(&table::Value::Number(64.0)));
    assert!(!differences(&recipe, &made.recipe).is_empty());

    let mut removed = before.clone();
    removed.second_brush = None;
    let dropped = updated(&recipe, &before, &removed, &|asset| asset.0.to_string());
    assert_eq!(dropped.recipe.second, None);
    assert!(differences(&recipe, &dropped.recipe).iter().any(|d| d == "second brush"));
}
