use super::*;
use crate::{
    AssetId, BrushCombine, BrushExecution, BrushMapping, BrushRule, BrushSensor, BrushSnapshot, BrushTip, BrushTipImage, DefaultBrushPreset, SecondColorSource,
    TaperMode, default_brush,
};
use needs::View;
use std::{cell::RefCell, collections::HashMap};

fn tool_of(brush: &BrushSnapshot) -> Tool {
    match brush.execution {
        BrushExecution::Clone => Tool::Clone,
        BrushExecution::Heal => Tool::Heal,
        BrushExecution::SpotHeal => Tool::SpotHeal,
        _ => Tool::Brush,
    }
}

fn through_text(brush: &BrushSnapshot, tool: Tool) -> (Converted, BrushSnapshot) {
    let pictures = RefCell::new(HashMap::new());
    let named = |id: &AssetId| {
        let mut pictures = pictures.borrow_mut();
        let name = format!("{:064x}", pictures.len());
        pictures.insert(name.clone(), id.clone());
        name
    };
    let mut made = from_snapshot(brush, &"0".repeat(32), "Test", tool, &named);
    let curves = smooth_curves(brush);
    draw_curves(&mut made.recipe, curves.iter().map(Vec::as_slice));
    let text = write(&made.recipe);
    let Reading::Recipe(read) = read(text.as_bytes()) else { panic!("{:?}\n{text}", read(text.as_bytes())) };
    assert_eq!(*read, made.recipe);
    assert_eq!(write(&read), text);
    let compiled = compile(&read, &|_, name| pictures.borrow().get(name).cloned()).unwrap_or_else(|refused| panic!("{refused:?}\n{text}"));
    (made, compiled.brush)
}

fn one_picture(tip: &mut BrushTip) {
    if let [asset] = tip.assets() { *tip = BrushTip::Mask(asset.clone()); }
}

fn without_what_the_engine_ignores(mut b: BrushSnapshot, recipe: &Recipe) -> BrushSnapshot {
    let still = BrushSnapshot::default();
    let view = View { recipe, part: &recipe.main };
    let grain = b.grain.is_some();
    for setting in table::settings().filter_map(|s| s.on(recipe.main.engine)).filter(|s| !view.applies(s)) { compile::put(&mut b, &setting, setting.default); }
    b.grain = b.grain.filter(|_| grain);
    b.seed = still.seed;
    b.color_rgba_linear = still.color_rgba_linear;
    b.fixed_auto_taper &= b.taper.mode == TaperMode::Auto;
    one_picture(&mut b.tip);
    if let Some(second) = &mut b.second_color { one_picture(&mut second.tip); }
    if let Some(second) = &mut b.second_brush {
        one_picture(&mut second.brush.tip);
        second.brush.stabilization = still.stabilization;
        rules_as_compiled(&mut second.brush, |_| true);
    }
    if b.color_dynamics.secondary_color_source == SecondColorSource::ColorPanel {
        b.color_dynamics.secondary_color_rgba_linear = still.color_dynamics.secondary_color_rgba_linear;
    }
    if b.contact.is_some() && b.execution != BrushExecution::Watercolor { (b.spacing, b.rendering.alpha_threshold) = (still.spacing, still.rendering.alpha_threshold); }
    if b.contact.is_some_and(|contact| contact.dry.is_some()) { b.hardness = still.hardness; }
    match b.execution {
        BrushExecution::Dry => (b.blender.rate, b.blender.reach) = (still.blender.rate, still.blender.reach),
        BrushExecution::Smudge => b.color_dynamics.stroke_saturation_jitter = 0.0,
        BrushExecution::Watercolor => {
            (b.wet_mix.attack, b.rendering.accumulation) = (still.wet_mix.attack, still.rendering.accumulation);
            table::contact(&mut b).pressure_gain = crate::BrushContact::default().pressure_gain;
        }
        BrushExecution::Liquify => b.flow = still.flow,
        _ => {}
    }
    b
}

fn rules_as_compiled(brush: &mut BrushSnapshot, spoken: impl Fn(usize) -> bool) {
    let steps = std::mem::replace(&mut brush.path.fade_steps, 0).max(1) as f32;
    let compiled = |mapping: &BrushMapping| {
        let mut mapping = mapping.clone();
        mapping.change_ranges(BrushSensor::FadeSteps, |end| end * steps);
        let said = mapping.rule.take().filter(|rule| rule.curve.is_some() || rule.scale.is_some() || !rule.when.is_empty());
        BrushMapping { rule: said.map(|rule| BrushRule { key: 0, ..(*rule).clone() }.into()), ..mapping }
    };
    brush.tip_images = brush.tip_images.iter().map(|image| BrushTipImage { rules: image.rules.iter().map(compiled).collect(), ..image.clone() }).collect();
    let mut mappings: Vec<_> = brush.mappings.iter().enumerate().filter(|(index, mapping)| spoken(*index) || mapping.is_starting_value()).map(|(_, mapping)| compiled(mapping)).collect();
    mappings.sort_by_key(|mapping| mapping.target as u8);
    brush.mappings = mappings.into();
}

fn differences(told: &BrushSnapshot, brush: &BrushSnapshot) -> Vec<String> {
    let [told, brush] = [told, brush].map(|brush| serde_json::to_value(brush).unwrap());
    let fields: std::collections::BTreeSet<_> = [&told, &brush].into_iter().flat_map(|brush| brush.as_object().unwrap().keys()).collect();
    fields.into_iter().filter(|field| told.get(field) != brush.get(field)).map(|field| format!("{field}: {:?} was {:?}", told.get(field), brush.get(field))).collect()
}

#[test]
fn every_built_in_brush_keeps_its_values_as_a_recipe() {
    for preset in DefaultBrushPreset::ALL {
        let brush = default_brush(preset);
        let (made, told) = through_text(&brush, tool_of(&brush));
        assert_eq!(made.left_out, [""; 0], "{preset:?}");
        let [mut brush, mut told] = [brush, told].map(|brush| without_what_the_engine_ignores(brush, &made.recipe));
        rules_as_compiled(&mut brush, |index| made.recipe.main.rules.iter().any(|rule| rule.id.starts_with(&format!("{index:02}-"))));
        rules_as_compiled(&mut told, |_| true);
        let differences = differences(&told, &brush);
        assert!(differences.is_empty(), "{preset:?}: {differences:#?}");
    }
}

#[test]
fn every_built_in_brush_makes_a_recipe_for_an_eraser() {
    for brush in DefaultBrushPreset::ALL.map(default_brush).into_iter().filter(|brush| tool_of(brush) == Tool::Brush) {
        let (made, told) = through_text(&brush, Tool::Eraser);
        assert_eq!((made.recipe.second_color, made.recipe.main.tip.second_color), (None, None));
        assert!(!told.mixes_stamp_paint());
    }
}

#[test]
fn what_the_format_has_no_place_for_is_named() {
    let left_out = |preset, change: &dyn Fn(&mut BrushSnapshot)| {
        let mut brush = default_brush(preset);
        change(&mut brush);
        through_text(&brush, Tool::Brush).0.left_out
    };
    let by_time = BrushMapping { sensor: BrushSensor::StrokeTime, ..BrushMapping::pressure_size() };
    assert_eq!(left_out(DefaultBrushPreset::Paintbrush, &|b| b.mappings = [by_time.clone()].into()), ["Diameter by StrokeTime"]);
    let wider = |combine| BrushMapping { combine, ..BrushMapping::pressure_size() };
    assert_eq!(left_out(DefaultBrushPreset::Paintbrush, &|b| b.mappings = [BrushCombine::Add, BrushCombine::Multiply].map(wider).into()), ["Diameter by Pressure comes after an addition"]);
    assert_eq!(left_out(DefaultBrushPreset::Pencil, &|b| b.color_dynamics.stamp_hue_jitter = 0.5), [""; 0]);
    assert_eq!(left_out(DefaultBrushPreset::Blur, &|b| b.aspect = 2.0), [""; 0]);
    assert_eq!(left_out(DefaultBrushPreset::Paintbrush, &|b| b.wet_mix.charge_depletion = 0.5), [""; 0]);
    let tips = BrushTip::Masks { assets: ["a", "b", "c"].map(AssetId::from).into(), order: crate::BrushTipOrder::Repeat };
    assert_eq!(left_out(DefaultBrushPreset::Smudge, &|b| b.tip = tips.clone()), ["2 tip images"]);
    assert_eq!(left_out(DefaultBrushPreset::Paintbrush, &|b| b.tip = tips.clone()), [""; 0]);
    assert_eq!(left_out(DefaultBrushPreset::GPen, &|b| {
        let mut second = crate::BrushSecond { join: crate::SecondBrushJoin::Multiply, ..Default::default() };
        second.brush.tip = BrushTip::Mask(AssetId::from("a"));
        b.second_brush = Some(second);
    }), ["second brush"]);
}

#[test]
fn a_second_brush_with_any_join_survives_conversion_and_compilation() {
    for join in crate::SecondBrushJoin::ACTIVE {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 48.0;
        brush.wet_mix.pull = 0.4;
        brush.second_color = Some(crate::TipSecondColor { tip: BrushTip::Mask(AssetId::from("test:bristles")), strength: 0.7 });
        let mut sub = default_brush(DefaultBrushPreset::Paintbrush);
        sub.spacing = 0.4;
        sub.opacity = 0.75;
        sub.rendering.anti_aliasing_strength = crate::AntiAliasingStrength::Medium;
        sub.shape.count = 3;
        sub.path.jitter_across = 0.6;
        sub.tip = BrushTip::Masks {
            assets: ["test:speck-1", "test:speck-2"].map(AssetId::from).into(),
            order: crate::BrushTipOrder::Random,
        };
        sub.grain = Some(crate::BrushGrain {
            texture: Some(AssetId::from("test:grain")),
            depth: 0.5,
            scale: 1.5,
            ..Default::default()
        });
        sub.mappings = [BrushMapping::pressure_size()].into();
        brush.second_brush = Some(crate::BrushSecond {
            brush: Box::new(sub),
            join,
            strength: 0.8,
            size_ratio: 1.25,
            size_offset: -6.0,
            main_size: None,
            main_flow: None,
        });
        let (made, told) = through_text(&brush, Tool::Brush);
        assert!(made.left_out.is_empty(), "{join:?}: {:?}", made.left_out);
        let second = told.second_brush.as_ref().expect("compiled second brush");
        assert_eq!(second.join, join);
        assert_eq!((second.strength, second.size_ratio, second.size_offset), (0.8, 1.25, -6.0));
        assert_eq!(second.brush.diameter, 54.0);
        assert_eq!(second.brush.spacing, 0.4);
        assert_eq!(second.brush.opacity, 0.75);
        assert_eq!([told.rendering, second.brush.rendering].map(|r| r.anti_aliasing_strength), [crate::AntiAliasingStrength::Weak, crate::AntiAliasingStrength::Medium]);
        assert_eq!(second.brush.shape.count, 3);
        assert_eq!(second.brush.path.jitter_across, 0.6);
        assert_eq!(second.brush.tip.assets().len(), 2);
        assert_eq!(second.brush.tip.order(), crate::BrushTipOrder::Random);
        assert_eq!(second.brush.grain.as_ref().map(|g| (g.depth, g.scale)), Some((0.5, 1.5)));
        assert_eq!(second.brush.mappings.len(), 1);
        assert_eq!(told.second_color.as_ref().map(|c| c.strength), Some(0.7));
        assert!(told.wet_mix.is_active());
        assert_eq!(second.resolved_diameter(96.0), 114.0);
    }
}
