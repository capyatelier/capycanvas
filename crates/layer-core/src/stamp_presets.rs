//! Built-in media drawn with image tips.
use crate::presets::in_own_frame;
use crate::tip_masks::*;
use crate::*;
use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

pub(crate) fn pressure(target: BrushTarget, light: f32, heavy: f32, power: f32) -> BrushMapping {
    BrushMapping {
        target,
        output_bias: light,
        output_scale: heavy - light,
        curve: BrushCurve { samples: BrushCurve::LINEAR.samples.map(|input| input.powf(power)) },
        ..BrushMapping::pressure_size()
    }
}

pub(crate) fn flow(light: f32, heavy: f32, power: f32) -> BrushMapping {
    pressure(BrushTarget::Flow, light, heavy, power)
}

pub(crate) fn size(light: f32, heavy: f32) -> BrushMapping {
    pressure(BrushTarget::Diameter, light, heavy, 1.)
}

pub(crate) fn speed(target: BrushTarget, slow: f32, fast: f32, range: [f32; 2]) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::Speed, input_min: range[0], input_max: range[1], ..pressure(target, slow, fast, 1.) }
}

pub(crate) fn tilt(target: BrushTarget, upright: f32, lean: f32) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::TiltMagnitude, ..pressure(target, upright, lean, 1.) }
}

fn added(mapping: BrushMapping) -> BrushMapping {
    BrushMapping { combine: BrushCombine::Add, ..mapping }
}

fn image(asset: &str) -> BrushTip {
    BrushTip::Mask(AssetId::from(asset))
}

pub(crate) fn images(assets: &[&str]) -> BrushTip {
    BrushTip::Masks { assets: assets.iter().copied().map(AssetId::from).collect(), order: BrushTipOrder::Random }
}

fn surface(texture: &str, mode: GrainBlendMode, depth: f32, contrast: f32, brightness: f32, scale: f32) -> Option<BrushGrain> {
    Some(BrushGrain { mode, contrast, brightness, scale, ..presets::fixed_paper_grain(texture, depth) })
}

fn pressed_paper(texture: &str, scale: f32) -> BrushGrain {
    BrushGrain { mode: GrainBlendMode::Contact, scale, ..presets::fixed_paper_grain(texture, 1.) }
}

fn pressed_picture(texture: &str, scale: f32) -> BrushGrain {
    BrushGrain { texture: Some(AssetId::from(texture)), mode: GrainBlendMode::Contact, scale, ..Default::default() }
}

fn printed_picture(texture: &str, scale: f32) -> BrushGrain {
    BrushGrain { texture: Some(AssetId::from(texture)), placement: GrainPlacement::PerStroke, scale, ..Default::default() }
}

fn running_picture(texture: &str, texture_width: f32, repeat_length: f32) -> BrushGrain {
    BrushGrain { placement: GrainPlacement::FollowsStroke, repeat_across: true, contact_gain: 4., texture_width, repeat_length, ..pressed_picture(texture, 1.) }
}

fn contact_paper(texture: &str, scale: f32) -> BrushGrain {
    BrushGrain { rotation_radians: 0.23, contact_gain: 4., contact_rim_fade: 1., ..pressed_paper(texture, scale) }
}

fn textured_eraser() -> BrushSnapshot {
    BrushSnapshot { color_rgba_linear: [0., 0., 0., 1.], hardness: 0.05, flow: 1., seed: 0x5345_5241, ..Default::default() }
}

fn spray_dust() -> Option<BrushGrain> {
    Some(presets::paper_grain(0.))
}

fn flipped(rotation_jitter: f32, size_jitter: f32) -> BrushShape {
    BrushShape { flip_x_probability: 0.5, flip_y_probability: 0.5, rotation_jitter, size_jitter, ..Default::default() }
}

fn scattered(jitter: f32, spacing_jitter: f32) -> BrushPath {
    BrushPath { jitter_along: jitter, jitter_across: jitter, spacing_jitter, ..Default::default() }
}

fn tufts(rotation_jitter: f32, size_jitter: f32) -> BrushShape {
    BrushShape { size_jitter, ..along_stroke(rotation_jitter) }
}

fn oil_load(pull: f32, charge_depletion: f32, attack: f32, blur: f32) -> BrushWetMix {
    BrushWetMix { attack, blur, ..paint_load(pull, charge_depletion) }
}

fn drawing_tooth(mode: GrainBlendMode, depth: f32, contrast: f32) -> Option<BrushGrain> {
    Some(BrushGrain { placement: GrainPlacement::PerStroke, mode, contrast, ..presets::paper_grain(depth) })
}

fn tooth(texture: &str, mode: GrainBlendMode, depth: f32, contrast: f32) -> Option<BrushGrain> {
    let texture = presets::fixed_paper_grain(texture, depth).texture;
    drawing_tooth(mode, depth, contrast).map(|grain| BrushGrain { texture, ..grain })
}

fn tumbling() -> BrushShape {
    BrushShape { rotation_jitter: 1., ..Default::default() }
}

fn along_stroke(rotation_jitter: f32) -> BrushShape {
    BrushShape { follow_direction: 1., rotation_jitter, ..Default::default() }
}

fn marker_ink() -> BrushRendering {
    BrushRendering { accumulation: BrushAccumulation::Max, blend_mode: BrushBlendMode::Multiply, ..Default::default() }
}

fn paint_load(pull: f32, charge_depletion: f32) -> BrushWetMix {
    BrushWetMix { pull, charge_depletion, mix_space: ColorMixSpace::Paint, ..Default::default() }
}

pub(crate) fn smear(pull: f32) -> BrushWetMix {
    BrushWetMix { charge: 0., attack: 0., dilution: 1., pull, mix_space: ColorMixSpace::Paint, ..Default::default() }
}

fn bristles(tip: &str, diameter: f32, wet_mix: BrushWetMix) -> BrushSnapshot {
    BrushSnapshot {
        tip: image(tip),
        diameter,
        spacing: 0.03,
        angle_radians: FRAC_PI_2,
        shape: along_stroke(0.),
        mappings: Arc::from([flow(0.25, 1., 1.2), size(0.8, 1.05)]),
        wet_mix,
        ..Default::default()
    }
}

fn within(mapping: BrushMapping, input_min: f32, input_max: f32) -> BrushMapping {
    BrushMapping { input_min, input_max, ..mapping }
}

fn between(target: BrushTarget, light: f64, heavy: f64) -> BrushMapping {
    BrushMapping { output_scale: (heavy - light) as f32, ..pressure(target, light as f32, heavy as f32, 1.) }
}

fn always(target: BrushTarget, value: f32) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::StrokeDistance, combine: BrushCombine::Replace, ..pressure(target, value, value, 1.) }
}

fn leaning(target: BrushTarget, lean: f64) -> BrushMapping {
    within(BrushMapping { sensor: BrushSensor::TiltMagnitude, ..between(target, 1., lean) }, 25_f32.to_radians(), 60_f32.to_radians())
}

fn fill(light: f64, heavy: f64) -> BrushMapping {
    between(BrushTarget::GrainFillGaps, light, heavy)
}

fn full_flow() -> BrushSnapshot {
    BrushSnapshot { flow: 1., wet_mix: BrushWetMix { mix_space: ColorMixSpace::Paint, ..Default::default() }, ..Default::default() }
}

fn drawn(mapping: BrushMapping, points: &[[f32; 2]]) -> BrushMapping {
    curved(mapping, points, false)
}

fn in_straight_lines(mapping: BrushMapping, points: &[[f32; 2]]) -> BrushMapping {
    let mapping = curved(mapping, points, true);
    let on_the_samples = points.iter().all(|[x, _]| BrushCurve::LINEAR.samples.contains(x));
    if on_the_samples { BrushMapping { rule: None, ..mapping } } else { mapping }
}

fn curved(mapping: BrushMapping, points: &[[f32; 2]], straight: bool) -> BrushMapping {
    let curve = RuleCurve::new(points, straight);
    let samples = BrushCurve::LINEAR.samples.map(|x| curve.sample(x));
    BrushMapping { curve: BrushCurve { samples }, rule: Some(Arc::new(BrushRule { key: 0, curve: Some(curve), when: Vec::new(), scale: None })), ..mapping }
}

fn wandering(target: BrushTarget, low: f64, high: f64, heights: [f32; 49]) -> BrushMapping {
    let points: Vec<_> = heights.iter().enumerate().map(|(i, height)| [(i as f32 * 10_000. / 48.).round() / 10_000., *height]).collect();
    drawn(over_length(between(target, low, high), 40.), &points)
}

fn picked_by<const N: usize>(weights: [f32; N]) -> Arc<[BrushTipImage]> {
    weights.map(|weight| BrushTipImage { when: Vec::new(), weight, rules: Arc::from([]) }).into()
}

fn over_length(mapping: BrushMapping, diameters: f32) -> BrushMapping {
    at_length(mapping, 0., diameters)
}

fn at_length(mapping: BrushMapping, from: f32, to: f32) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::StrokeDiameters, ..within(mapping, from, to) }
}

fn at_speed(mapping: BrushMapping, slow: f32, fast: f32) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::Speed, ..within(mapping, slow, fast) }
}

fn after_start(mapping: BrushMapping, from: f32, to: f32) -> BrushMapping {
    scaled(mapping, BrushSensor::StrokeDiameters, from, to)
}

fn when_fast(mapping: BrushMapping, from: f32, to: f32) -> BrushMapping {
    scaled(mapping, BrushSensor::Speed, from, to)
}

fn scaled(mapping: BrushMapping, sensor: BrushSensor, input_min: f32, input_max: f32) -> BrushMapping {
    let mut rule = mapping.rule.as_deref().cloned().unwrap_or(BrushRule { key: 0, curve: None, when: Vec::new(), scale: None });
    rule.scale = Some(BrushRuleScale { sensor, input_min, input_max, curve: None });
    BrushMapping { rule: Some(Arc::new(rule)), ..mapping }
}

const UPRIGHT: Option<f32> = Some(0.001 * std::f32::consts::PI / 180.);

pub(crate) fn turned_by_lean(brush: BrushSnapshot, degrees: f32) -> BrushSnapshot {
    let start = brush.angle_radians;
    let end = start + brush.shape.follow_direction * std::f32::consts::TAU;
    let when = vec![BrushCondition { sensor: BrushSensor::TiltMagnitude, range: [None, UPRIGHT] }];
    let upright = BrushMapping {
        sensor: BrushSensor::Direction, combine: BrushCombine::Replace,
        rule: Some(Arc::new(BrushRule { key: 0, curve: None, when, scale: None })),
        ..pressure(BrushTarget::Rotation, start, end, 1.)
    };
    BrushSnapshot {
        angle_radians: degrees.to_radians(),
        shape: BrushShape { follow_direction: 0., follow_tilt: 1., ..brush.shape },
        mappings: [upright].into_iter().chain(brush.mappings.iter().cloned()).collect(),
        ..brush
    }
}

fn pulled_along_lean(brush: BrushSnapshot) -> BrushSnapshot {
    let degrees = brush.angle_radians.to_degrees();
    turned_by_lean(BrushSnapshot { shape: BrushShape { follow_direction: 1., ..brush.shape }, ..brush }, degrees)
}

fn along_length(target: BrushTarget, start: f32, end: f32, diameters: f32) -> BrushMapping {
    over_length(pressure(target, start, end, 1.), diameters)
}

fn turned_per_stroke(degrees: f32) -> BrushMapping {
    added(BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::Rotation, -degrees.to_radians(), degrees.to_radians(), 1.) })
}

fn from_stamp_to_stamp(first: f32, last: f32, mapping: BrushMapping) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::FadeSteps, ..within(mapping, first - 1., last - 1.) }
}

const LANDING_STEPS: u32 = 15;

fn by_stamp(target: BrushTarget, values: [f32; 16]) -> BrushMapping {
    let (low, high) = values.iter().fold((f32::MAX, f32::MIN), |(low, high), value| (low.min(*value), high.max(*value)));
    let curve = BrushCurve { samples: values.map(|value| (value - low) / (high - low)) };
    BrushMapping { sensor: BrushSensor::FadeSteps, curve, ..pressure(target, low, high, 1.) }
}

fn landing_steps(target: BrushTarget, first: f32, after: [f32; 2]) -> BrushMapping {
    by_stamp(target, std::array::from_fn(|step| if step == 0 { first } else { after[0] + (after[1] - after[0]) * (step - 1) as f32 / 14. }))
}

fn on_stamps(first: u32, last: u32, key: u32, mapping: BrushMapping) -> BrushMapping {
    let range = [first, last].map(|stamp| Some((stamp - 1) as f32 / LANDING_STEPS as f32));
    let when = vec![BrushCondition { sensor: BrushSensor::FadeSteps, range }];
    BrushMapping { rule: Some(Arc::new(BrushRule { key, curve: None, when, scale: None })), ..mapping }
}

fn sumi_landing_ink(kept: f32) -> BrushMapping {
    let [light, heavy] = [-0.12482853, 1.6035666].map(|ink| kept + (1. - kept) * ink);
    let curve = BrushCurve { samples: [0.0952381, 0., 0.007936508, 0.017857144, 0.032539684, 0.030555556, 0.027777778, 0.026984127, 0.027777778, 0.025793651, 0.021428572, 0.63293654, 0.6003968, 1., 0.86944443, 0.709127] };
    BrushMapping { curve, ..pressure(BrushTarget::GrainFillGaps, light, heavy, 1.) }
}

fn sumi_landing_gaps() -> BrushMapping {
    let shares = [0.5694, 1.375, 0.6875, 0.1375, 0.1375, 1.375, 1.71875, 1.71875, 1.71875, 1.71875, 2.253125, 2.253125, 2.253125, 2.253125, 1.2919, 0.];
    let shares: [[f32; 2]; 16] = std::array::from_fn(|step| [BrushCurve::LINEAR.samples[step], shares[step] / 2.253125]);
    let scale = BrushRuleScale { sensor: BrushSensor::FadeSteps, input_min: 0., input_max: 1., curve: Some(RuleCurve::new(&shares, true)) };
    let curve = BrushCurve { samples: [0.9354839, 1., 0.9516129, 0.83870965, 0.83870965, 0.6579974, 0.50092655, 0.38524508, 0.2967377, 0.22697899, 0.17067276, 0.12432999, 0.08556245, 0.0526825, 0.024465036, 0.] };
    let rule = Some(Arc::new(BrushRule { key: 0, curve: None, when: Vec::new(), scale: Some(scale) }));
    BrushMapping { curve, rule, ..added(pressure(BrushTarget::Spacing, 0., 0.3016115, 1.)) }
}

fn ink_stroke(texture: &str, contact_fill: f32, repeat_length: f32) -> BrushGrain {
    BrushGrain {
        texture: Some(AssetId::from(texture)), placement: GrainPlacement::FollowsStroke, mode: GrainBlendMode::Contact,
        contrast: 0.025, contact_gain: 4., contact_fill, repeat_length, ..Default::default()
    }
}

fn ink_tuft(tip: BrushTip, diameter: f32, degrees: f32, width: [f32; 2], more: &[BrushMapping]) -> BrushSnapshot {
    let touch = within(flow(0., 1., 1.), 0., 0.02);
    BrushSnapshot {
        tip, diameter, flow: 1., spacing: 0.012, angle_radians: degrees.to_radians(),
        mappings: [size(width[0], width[1]), touch].iter().chain(more).cloned().collect(),
        ..Default::default()
    }
}

fn soft_tail() -> BrushMapping {
    let curve = BrushCurve { samples: [0., 0.096667, 0.193333, 0.29, 0.388, 0.486, 0.584, 0.646667, 0.709333, 0.772, 0.817, 0.862, 0.907, 0.938, 0.969, 1.] };
    BrushMapping { curve, ..within(pressure(BrushTarget::GrainFillGaps, 2.85, 1., 1.), 0.07, 0.25) }
}

fn strongest_stamp() -> BrushRendering {
    BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() }
}

fn paired(main: BrushSnapshot, join: SecondBrushJoin, strength: f32, size_ratio: f64, second: BrushSnapshot) -> BrushSnapshot {
    let diameter = BrushSecond::diameter_for(main.diameter.into(), size_ratio, 0.);
    let brush = Box::new(BrushSnapshot { diameter, seed: recipe::part_seed("second"), ..second });
    BrushSnapshot { second_brush: Some(BrushSecond { brush, join, strength, size_ratio, ..Default::default() }), ..main }
}

fn landing_tuft(touch: &str, face: &str, diameter: f32, degrees: f32, opening_width: f32, more: &[BrushMapping]) -> BrushSnapshot {
    let tip = BrushTip::Masks { assets: [touch, face].map(AssetId::from).into(), order: BrushTipOrder::Once };
    let key = more.len() as u32 + 4;
    let landing = [
        on_stamps(1, 1, key, pressure(BrushTarget::GrainFillGaps, 0., 0., 1.)),
        on_stamps(1, 1, key, added(within(pressure(BrushTarget::GrainFillGaps, 1.4, 0., 1.), 0.22, 0.4))),
        on_stamps(1, 1, key, added(BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::GrainFillGaps, 0.2, 0.85, 1.) })),
        on_stamps(1, 1, key + 3, turned_per_stroke(9.)),
        landing_steps(BrushTarget::Diameter, 1., [opening_width, 1.]),
    ];
    let mappings = [more, &landing].concat();
    BrushSnapshot { path: BrushPath { fade_steps: LANDING_STEPS, ..Default::default() }, ..ink_tuft(tip, diameter, degrees, [0.06, 1.04], &mappings) }
}

fn trailing_grain(texture: &str, texture_width: f32, repeat_length: f32, contact_gain: f32, edge_softness: f32) -> BrushGrain {
    BrushGrain { placement: GrainPlacement::FollowsStroke, texture_width, repeat_length, contact_gain, edge_softness, ..pressed_picture(texture, 1.) }
}

fn dry_hairs(tip: &str, aspect: f32, spacing: f32, grain: BrushGrain, rules: &[BrushMapping]) -> BrushSnapshot {
    BrushSnapshot {
        tip: image(tip),
        aspect,
        angle_radians: FRAC_PI_2,
        spacing,
        shape: along_stroke(0.),
        rendering: strongest_stamp(),
        grain: Some(grain),
        mappings: rules.into(),
        ..full_flow()
    }
}

fn at_random(target: BrushTarget, low: f64, high: f64) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::Random, ..between(target, low, high) }
}

fn loose_grains(count: u8, continuous_rate_hz: f32, [jitter_along, jitter_across]: [f32; 2], more: &[BrushMapping]) -> BrushSnapshot {
    let rules = [
        pressure(BrushTarget::Diameter, 0.5, 1., 0.7),
        pressure(BrushTarget::Count, 0.27, 1., 1.05),
        flow(0.45, 1., 1.),
        tilt(BrushTarget::Aspect, 1., 1.45),
        speed(BrushTarget::Flow, 1., 0.58, [110., 600.]),
    ];
    BrushSnapshot {
        hardness: 0.95,
        shape: BrushShape { count, count_jitter: 0.45, rotation_jitter: 1., size_jitter: 0.6, ..Default::default() },
        path: BrushPath {
            continuous_rate_hz, jitter_across, jitter_along, particle_bias: 0.35, scatter_radial: true, spacing_jitter: 0.6, ..Default::default()
        },
        mappings: rules.iter().chain(more).cloned().collect(),
        ..Default::default()
    }
}

fn dust_bed(tips: &[&str], spacing: f32, [jitter_along, jitter_across]: [f32; 2], [size, flow, aspect]: [[f64; 2]; 3]) -> BrushSnapshot {
    BrushSnapshot {
        tip: images(tips),
        spacing,
        path: BrushPath { jitter_along, jitter_across, spacing_jitter: 1., ..Default::default() },
        shape: BrushShape { flip_x_probability: 0.5, ..tumbling() },
        rendering: strongest_stamp(),
        mappings: Arc::from([
            at_random(BrushTarget::Diameter, size[0], size[1]), within(between(BrushTarget::Flow, 0., 1.), 0.08, 0.5),
            at_random(BrushTarget::Flow, flow[0], flow[1]), at_random(BrushTarget::Aspect, aspect[0], aspect[1]),
        ]),
        ..full_flow()
    }
}

pub(crate) fn stamp_brush(preset: DefaultBrushPreset) -> BrushSnapshot {
    use DefaultBrushPreset as P;
    use GrainBlendMode::{Height, LinearHeight, Subtract};
    match preset {
        P::Sketcher => in_own_frame(|| turned_by_lean(BrushSnapshot {
            tip: image(SPLIT_LEAD_NATURAL_TIP_ASSET),
            diameter: 22.,
            flow: 0.6,
            spacing: 0.05,
            angle_radians: 0.5,
            shape: BrushShape { rotation_jitter: 0.06, ..Default::default() },
            path: BrushPath { jitter_across: 0.02, ..Default::default() },
            grain: drawing_tooth(Height, 0.42, 0.35),
            mappings: Arc::from([flow(0.24, 1., 1.2), size(0.75, 1.15), leaning(BrushTarget::Diameter, 2.)]),
            ..Default::default()
        }, -120.)),
        P::Chisel => in_own_frame(|| turned_by_lean(BrushSnapshot {
            tip: image(CHISEL_FELT_NATURAL_TIP_ASSET),
            diameter: 46.,
            aspect: 3.4,
            angle_radians: -0.7,
            shape: BrushShape { follow_twist: 1., ..Default::default() },
            flow: 1.,
            spacing: 0.02,
            rendering: marker_ink(),
            grain: tooth("bristol", LinearHeight, 0.3, 0.),
            mappings: Arc::from([size(0.85, 1.), flow(0.6, 1.1, 1.)]),
            ..Default::default()
        }, 90.)),
        P::BulletTip => in_own_frame(|| BrushSnapshot {
            tip: image(BULLET_FELT_NATURAL_TIP_ASSET),
            diameter: 30.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.03,
            shape: along_stroke(0.024),
            path: BrushPath { spacing_jitter: 0.17, ..Default::default() },
            rendering: marker_ink(),
            mappings: Arc::from([size(0.88, 1.06), flow(0.96, 1., 1.), speed(BrushTarget::Flow, 1.14, 0.9, [0., 900.])]),
            ..Default::default()
        }),
        P::BrushNib => in_own_frame(|| BrushSnapshot {
            tip: image(ACRYLIC_ROUND_R3V1_01_TIP_ASSET),
            diameter: 44.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            opacity: 0.95,
            spacing: 0.025,
            shape: along_stroke(0.),
            rendering: marker_ink(),
            grain: tooth("bristol", LinearHeight, 0.15, 0.),
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.03, 1.3, 1.2), flow(0.7, 1., 1.)]),
            ..Default::default()
        }),
        P::PaintMarker => in_own_frame(|| BrushSnapshot {
            tip: image(PAINT_FELT_NATURAL_TIP_ASSET),
            diameter: 28.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.03,
            shape: along_stroke(0.),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() },
            grain: drawing_tooth(Height, 0.3, 0.4),
            mappings: Arc::from([
                size(0.85, 1.2),
                flow(0.65, 1.25, 1.),
                pressure(BrushTarget::GrainDepth, 1., 0.45, 1.),
                speed(BrushTarget::Flow, 1., 0.92, [120., 600.]),
            ]),
            ..Default::default()
        }),
        P::Smoky => in_own_frame(|| BrushSnapshot {
            tip: images(&[CHALK_DUST_TIP_ASSET, DUSTY_CORE_TIP_ASSET]),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 0.62,
            spacing: 0.055,
            shape: BrushShape { follow_direction: 1., ..flipped(1., 0.) },
            rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, ..Default::default() },
            grain: surface("cold_press", Subtract, 0.55, 0.48, 0., 0.8),
            mappings: Arc::from([
                flow(0.08, 1., 1.4),
                size(0.68, 1.06),
                added(pressure(BrushTarget::GrainDepth, 0.18, -0.08, 1.)),
                BrushMapping { input_min: 0.42, input_max: 0.92, ..tilt(BrushTarget::Diameter, 1., 1.65) },
                BrushMapping { input_min: 0.42, input_max: 0.92, ..tilt(BrushTarget::Flow, 1., 0.56) },
                added(BrushMapping { input_min: 0.42, input_max: 0.92, ..tilt(BrushTarget::GrainDepth, 0., 0.32) }),
                speed(BrushTarget::Flow, 1., 0.52, [120., 650.]),
                added(speed(BrushTarget::GrainDepth, 0., 0.32, [120., 650.])),
            ]),
            ..Default::default()
        }),
        P::PowderPastel => in_own_frame(|| paired(BrushSnapshot {
            tip: image(POWDER_CAKE_TIP_ASSET),
            diameter: 64.,
            angle_radians: FRAC_PI_2,
            spacing: 0.05,
            shape: along_stroke(0.3),
            rendering: strongest_stamp(),
            grain: tooth("cold_press", Height, 0.5, 0.45).map(|grain| BrushGrain { scale: 1.9, ..grain }),
            mappings: Arc::from([flow(0.2, 1., 1.9), size(0.85, 1.)]),
            ..Default::default()
        }, SecondBrushJoin::LinearLight, 1., 1.3, BrushSnapshot {
            tip: image(CRUMBLED_DISC_TIP_ASSET),
            spacing: 0.2,
            shape: tumbling(),
            rendering: strongest_stamp(),
            grain: Some(BrushGrain { depth: 0.6, ..printed_picture(PASTEL_GRIT_STROKE_TEXTURE, 1.) }),
            mappings: Arc::from([]),
            ..full_flow()
        })),
        P::OilStick => in_own_frame(|| paired(BrushSnapshot {
            tip: image(WAX_STICK_NATURAL_TIP_ASSET),
            diameter: 48.,
            flow: 0.24,
            spacing: 0.04,
            shape: along_stroke(0.),
            grain: surface("cold_press", Height, 0.65, 0.4, 0., 1.),
            mappings: Arc::from([flow(0.18, 1., 1.5), size(0.8, 1.1)]),
            wet_mix: paint_load(0.87, 0.),
            ..Default::default()
        }, SecondBrushJoin::Normal, 1., 1., BrushSnapshot {
            tip: image(WAX_STICK_NATURAL_TIP_ASSET),
            spacing: 0.1,
            shape: along_stroke(0.),
            rendering: strongest_stamp(),
            grain: Some(BrushGrain { edge_softness: 0.15, ..pressed_paper("cold_press", 1.) }),
            mappings: Arc::from([fill(-0.25, 1.05)]),
            ..full_flow()
        })),
        P::Scumble => in_own_frame(|| BrushSnapshot {
            tip: images(&[THRUMPTON_R2_01_TIP_ASSET, THRUMPTON_R2_02_TIP_ASSET, THRUMPTON_R2_03_TIP_ASSET, THRUMPTON_R2_04_TIP_ASSET]),
            diameter: 96.,
            flow: 1.,
            spacing: 0.05,
            aspect: 1.13,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.23, output_bias: 0.77, curve: BrushCurve { samples: [0., 0.050851014, 0.10900153, 0.17026798, 0.23364991, 0.29865283, 0.36497742, 0.43242168, 0.50083953, 0.57012016, 0.64017636, 0.71093774, 0.7823462, 0.8543529, 0.9269162, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.45, output_bias: 0.45, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.15, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.105, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.4, output_bias: 0.78, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.35, output_scale: -0.28, output_bias: 1.28, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 10., output_scale: -0.45, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.03, output_bias: 0.12, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.38, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.18, output_bias: 1.18, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
            ]),
            shape: BrushShape { size_jitter: 0.045, rotation_jitter: 0.016, follow_direction: 1., follow_twist: 1., flip_x_probability: 0.5, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(THRUMPTON_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.32, contact_fill: 1.76,
                interior_streaks: 0.12,
                edge_softness: 0.1,
                texture_width: 1.45,
                spread_with_pressure: 0.12,
                gaps_stay_empty: true,
                contact_gain: 3.92,
                contact_contrast: 1.42,
                contact_rim_relief: 0.28,
                ..Default::default()
            }),
            ..Default::default()
        }),
        P::SprayCan => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                SPRAY_CLOUD_01_TIP_ASSET, SPRAY_CLOUD_02_TIP_ASSET, SPRAY_CLOUD_03_TIP_ASSET, SPRAY_CLOUD_04_TIP_ASSET,
                SPRAY_CLOUD_05_TIP_ASSET, SPRAY_CLOUD_06_TIP_ASSET, SPRAY_CLOUD_07_TIP_ASSET, SPRAY_CLOUD_08_TIP_ASSET,
            ]),
            diameter: 92.,
            hardness: 1.,
            flow: 0.98,
            spacing: 0.2,
            grain: spray_dust(),
            shape: flipped(1., 0.045),
            path: BrushPath { continuous_rate_hz: 8., ..Default::default() },
            mappings: Arc::from([
                size(1.12, 1.),
                BrushMapping {
                    curve: BrushCurve { samples: [0., 0.018, 0.04, 0.08, 0.15, 0.24, 0.35, 0.48, 0.62, 0.76, 0.88, 0.95, 0.98, 1., 1., 1.] },
                    ..flow(0.035, 1., 1.)
                },
                BrushMapping { sensor: BrushSensor::Speed, input_min: 350., input_max: 1050., ..pressure(BrushTarget::Flow, 1., 0.54, 1.05) },
                tilt(BrushTarget::Diameter, 1., 1.28),
                pressure(BrushTarget::Spacing, 1.45, 1., 1.),
            ]),
            ..Default::default()
        }),
        P::Spatter => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                SPATTER_01_TIP_ASSET, SPATTER_02_TIP_ASSET, SPATTER_03_TIP_ASSET,
                SPATTER_04_TIP_ASSET, SPATTER_05_TIP_ASSET, SPATTER_06_TIP_ASSET,
            ]),
            diameter: 110.,
            flow: 1.,
            spacing: 0.2,
            shape: BrushShape { size_jitter: 0.5, ..tumbling() },
            path: BrushPath { jitter_along: 0.5, jitter_across: 0.3, ..Default::default() },
            mappings: Arc::from([size(0.8, 1.1), pressure(BrushTarget::Spacing, 2.6, 0.7, 0.7)]),
            ..Default::default()
        }),
        P::Bright => in_own_frame(|| BrushSnapshot {
            tip: images(&[BRIGHTLING_R3V1_01_TIP_ASSET, BRIGHTLING_R3V1_02_TIP_ASSET, BRIGHTLING_R3V1_03_TIP_ASSET, BRIGHTLING_R3V1_04_TIP_ASSET]),
            diameter: 80.,
            flow: 1.,
            spacing: 0.035,
            aspect: 1.05,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.35, output_bias: 0.65, curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.55, output_scale: -0.05, output_bias: 1.05, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 12., output_scale: -0.78, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { combine: BrushCombine::Replace, ..between(BrushTarget::GrainInteriorStreaks, 0.95, 0.8) },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.08, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.42, output_bias: 0.63, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.0375, output_bias: 1.0375, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.11, output_bias: -0.055, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.86, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                at_length(between(BrushTarget::Opacity, 1., 0.771), 0.35, 1.2),
                added(within(between(BrushTarget::Opacity, 0.25, 0.), 0.15, 0.45)),
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.024, rotation_jitter: 0.007, follow_direction: 1., follow_twist: 1., tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(BRIGHTLING_LOOSE_FRINGE_2_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 1.5,
                interior_streaks: 0.95,
                edge_softness: 0.09,
                texture_width: 1.05,
                spread_with_pressure: 0.14,
                repeat_length: 16.,
                contact_gain: 1.4,
                contact_contrast: 2.4,
                contact_rim_relief: 0.23,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.897, over_paint: 0.45, mix_space: ColorMixSpace::Paint, blur: 0.38, ..Default::default() },
            ..Default::default()
        }),
        P::TexturedSmear => in_own_frame(|| BrushSnapshot {
            flow: 0.4,
            grain: tooth("rough", Subtract, 0.6, 0.4).map(|grain| BrushGrain { scale: 0.5, ..grain }),
            mappings: Arc::from([flow(0.2, 1., 1.)]),
            ..bristles(CLOTH_PAD_NATURAL_TIP_ASSET, 110., smear(0.1))
        }),
        P::CanvasSmear => in_own_frame(|| BrushSnapshot {
            diameter: 110.,
            hardness: 0.9,
            flow: 0.25,
            spacing: 0.05,
            grain: drawing_tooth(Subtract, 1., 0.5).map(|grain| BrushGrain { placement: GrainPlacement::CanvasFixed, ..grain }),
            mappings: Arc::from([flow(0.2, 1., 1.)]),
            wet_mix: smear(0.3),
            ..Default::default()
        }),
        P::StreakySmear => in_own_frame(|| BrushSnapshot {
            aspect: 1.8,
            flow: 0.38,
            shape: BrushShape { follow_twist: 1., ..along_stroke(0.) },
            mappings: Arc::from([flow(0.2, 1., 1.), tilt(BrushTarget::Aspect, 1., 0.73)]),
            ..bristles(SMEAR_COMB_NATURAL_TIP_ASSET, 110., smear(0.1))
        }),
        P::WatercolorBlender => in_own_frame(|| BrushSnapshot {
            tip: images(&[PA5_NATURAL_GRAIN_01_TIP_ASSET]),
            diameter: 190.,
            flow: 1.,
            spacing: 0.35,
            shape: along_stroke(0.),
            rendering: BrushRendering { alpha_threshold: 0.52, ..Default::default() },
            mappings: Arc::from([size(0.37, 1.)]),
            execution: BrushExecution::Smudge,
            wet_mix: BrushWetMix { pull: 0.985, mix_space: ColorMixSpace::Paint, ..Default::default() },
            blender: BrushBlender { reach: 0.08, rate: 16., ..Default::default() },
            ..Default::default()
        }),
        P::GouacheFlat => in_own_frame(|| paired(BrushSnapshot {
            tip: images(&[GOUACHE_R3V2_01_TIP_ASSET, GOUACHE_R3V2_02_TIP_ASSET, GOUACHE_R3V2_03_TIP_ASSET, GOUACHE_R3V2_04_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.035,
            aspect: 1.03,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.35, output_bias: 0.65, curve: BrushCurve { samples: [0., 0.097400576, 0.17678577, 0.25054502, 0.32087296, 0.38875476, 0.45474884, 0.5192133, 0.5823967, 0.64448094, 0.7056048, 0.76587737, 0.8253865, 0.8842047, 0.94239205, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.15, output_bias: 0.85, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.65, output_scale: -0.12, output_bias: 1.12, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 17., output_scale: -0.48, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.07, output_bias: 0.095, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.42, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.6, output_bias: 0.6, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.09, output_bias: 1.09, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.12, output_bias: -0.06, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.3, output_bias: 0.84, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Add, input_min: 0.75, input_max: 0.9, output_scale: 0.3, output_bias: 0., curve: BrushCurve::LINEAR, rule: None },
            ]),
            shape: BrushShape { size_jitter: 0.028, rotation_jitter: 0.008, follow_direction: 1., follow_twist: 1., tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(GOUACHE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.16,
                contact_fill: 1.38,
                interior_streaks: 0.095,
                edge_softness: 0.095,
                texture_width: 1.3,
                spread_with_pressure: 0.15,
                repeat_length: 10.,
                contact_gain: 1.12,
                contact_contrast: 1.28,
                contact_rim_relief: 0.24,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.1, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }, SecondBrushJoin::Multiply, 1., 1.35, dry_hairs(FRAYED_FLAT_TIP_ASSET, 2., 0.05, BrushGrain { paper_tooth: 0.6, ..trailing_grain(THRUMPTON_STROKE_TEXTURE, 1.1, 4., 2., 0.15) }, &[
            at_length(between(BrushTarget::Aspect, 0.5, 1.), 0.1, 0.8),
            when_fast(in_straight_lines(fill(0.1, 1.), &[[0., 0.], [0.6, 0.3], [1., 1.]]), 900., 1800.), within(fill(0.25, 1.6), 0.1, 0.7),
        ]))),
        P::AcrylicRound => in_own_frame(|| BrushSnapshot {
            tip: images(&[ACRYLIC_ROUND_R3V1_01_TIP_ASSET, ACRYLIC_ROUND_R3V1_02_TIP_ASSET, ACRYLIC_ROUND_R3V1_03_TIP_ASSET, ACRYLIC_ROUND_R3V1_04_TIP_ASSET]),
            diameter: 80.,
            flow: 1.,
            spacing: 0.031,
            aspect: 0.86,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                in_straight_lines(between(BrushTarget::Diameter, 0., 1.), &[[0., 0.02], [0.2, 0.12], [0.4, 0.4], [0.65, 0.75], [1., 1.]]),
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.15, output_bias: 0.85, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.23, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.161, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 20., output_scale: -0.6, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 0.75, output_scale: -0.05, output_bias: 0.085, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.46, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 350., input_max: 1800., output_scale: -0.15, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.95, output_bias: 0.15, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.3, output_bias: 0.85, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.16, output_bias: 0.92, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: -0.12, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.09, ..Default::default() },
            shape: BrushShape { size_jitter: 0.026, rotation_jitter: 0.014, follow_direction: 0.95, flip_x_probability: 0.5, tilt_gradation: 0.13, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(ACRYLIC_ROUND_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.07,
                contact_fill: 1.29,
                interior_streaks: 0.035,
                edge_softness: 0.125,
                texture_width: 1.2,
                spread_with_pressure: 0.19,
                repeat_length: 13.,
                contact_gain: 1.13,
                contact_contrast: 1.22,
                contact_rim_relief: 0.24,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.65, mix_space: ColorMixSpace::Paint, blur: 0.4, ..Default::default() },
            ..Default::default()
        }),
        P::Scrub => in_own_frame(|| BrushSnapshot {
            flow: 0.2,
            spacing: 0.05,
            shape: along_stroke(0.3),
            grain: tooth("cold_press", Height, 0.45, 0.2),
            mappings: Arc::from([
                flow(0.25, 1., 1.2),
                size(0.8, 1.05),
                tilt(BrushTarget::Diameter, 1., 1.25),
                speed(BrushTarget::Flow, 1., 0.78, [120., 600.]),
                added(speed(BrushTarget::GrainDepth, 0., 0.1, [120., 600.])),
            ]),
            ..bristles(SCUMBLE_RAG_TIP_ASSET, 100., paint_load(0.5, 0.008))
        }),
        P::Spotter => in_own_frame(|| BrushSnapshot {
            tip: images(&[SPOTT_BLOT_01_TIP_ASSET, SPOTT_BLOT_02_TIP_ASSET, SPOTT_BLOT_03_TIP_ASSET, SPOTT_BLOT_04_TIP_ASSET]),
            diameter: 96.,
            flow: 1.,
            spacing: 0.04,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.7, output_bias: 0.4, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Random, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.11111111, output_bias: 1., curve: BrushCurve { samples: [0., 0.060402684, 0.12162162, 0.18367347, 0.24657534, 0.31034482, 0.375, 0.44055945, 0.5070422, 0.5744681, 0.64285713, 0.7122302, 0.7826087, 0.8540146, 0.9264706, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: 1.72, output_bias: 0.92, curve: BrushCurve { samples: [0., 0.040620156, 0.08496124, 0.13302326, 0.1848062, 0.24031007, 0.2995349, 0.3624806, 0.42914727, 0.49953488, 0.5736434, 0.65147287, 0.7330232, 0.8182946, 0.9072868, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDistance, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 60., output_scale: -0.8, output_bias: 1.8, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 10., output_scale: -0.3, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDistance, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 96., output_scale: 0.06, output_bias: 0., curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { jitter_across: 0.03, ..Default::default() },
            shape: BrushShape { size_jitter: 0.12, rotation_jitter: 0.06, follow_direction: 1., flip_x_probability: 0.5, flip_y_probability: 0.5, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SPOTT_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_gain: 1.75, brightness: -0.12, contact_fill: 1.06,
                interior_streaks: 0.06,
                edge_softness: 0.12,
                texture_width: 1.6,
                repeat_length: 14.,
                contact_contrast: 1.3,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { charge_depletion: 0.002, pull: 0.15, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::AllaPrima => in_own_frame(|| BrushSnapshot {
            tip: images(&[THICK_OIL_PAINT_R3V2_01_TIP_ASSET, THICK_OIL_PAINT_R3V2_02_TIP_ASSET, THICK_OIL_PAINT_R3V2_03_TIP_ASSET, THICK_OIL_PAINT_R3V2_04_TIP_ASSET]),
            diameter: 100.,
            flow: 1.,
            spacing: 0.035,
            aspect: 1.03,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.72, curve: BrushCurve { samples: [0., 0.114584796, 0.19950372, 0.27594593, 0.34735614, 0.41524366, 0.48044977, 0.54350734, 0.60478216, 0.6645398, 0.72298115, 0.78026325, 0.8365117, 0.8918292, 0.9463013, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.85, output_scale: -0.14, output_bias: 1.14, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 32., output_scale: -0.12, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { combine: BrushCombine::Replace, ..between(BrushTarget::GrainInteriorStreaks, 0.7, 0.5) },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.04, output_bias: 0.96, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.105, output_bias: 1.105, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                at_length(between(BrushTarget::Opacity, 1., 0.808), 0.05, 0.4),
                added(within(between(BrushTarget::Opacity, 0.25, 0.), 0.15, 0.45)),
                at_length(between(BrushTarget::GrainInteriorStreaks, 0.3, 1.), 0., 0.8),
            ]),
            path: BrushPath { spacing_jitter: 0.18, ..Default::default() },
            shape: BrushShape { size_jitter: 0.036, rotation_jitter: 0.012, follow_direction: 1., follow_twist: 1., flip_x_probability: 0.5, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(THICK_OIL_BODY_2_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 1.62,
                interior_streaks: 0.7,
                edge_softness: 0.115,
                texture_width: 1.8,
                spread_with_pressure: 0.12,
                repeat_length: 16.,
                repeat_across: true,
                contact_gain: 2.2,
                contact_rim_relief: 0.23,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { charge_depletion: 0.003, pull: 0.841, over_paint: 0.25, mix_space: ColorMixSpace::Paint, blur: 0.38, ..Default::default() },
            ..Default::default()
        }),
        P::HogFlat => in_own_frame(|| paired(BrushSnapshot {
            tip: images(&[OIL_PAINT_R3V1_01_TIP_ASSET, OIL_PAINT_R3V1_02_TIP_ASSET, OIL_PAINT_R3V1_03_TIP_ASSET, OIL_PAINT_R3V1_04_TIP_ASSET]),
            diameter: 110.,
            flow: 1.,
            spacing: 0.035,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.72, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.68, output_bias: 0.62, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.7, output_scale: -0.06, output_bias: 1.06, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 16., output_scale: -0.72, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.085, output_bias: 0.14, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.48, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1., output_bias: 0.6, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.045, output_bias: 1.045, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1., output_bias: 0.6, curve: BrushCurve::LINEAR, rule: None },
                at_length(between(BrushTarget::Opacity, 1., 0.75), 0.35, 1.2),
                added(within(between(BrushTarget::Opacity, 0.25, 0.), 0.15, 0.45)),
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.035, rotation_jitter: 0.014, follow_direction: 1., follow_twist: 1., flip_x_probability: 0.5, tilt_gradation: 0.13, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(OIL_PAINT_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.2,
                contact_fill: 1.28,
                interior_streaks: 0.14,
                edge_softness: 0.115,
                texture_width: 1.55,
                spread_with_pressure: 0.19,
                repeat_length: 7.,
                contact_gain: 1.37,
                contact_contrast: 1.32,
                contact_rim_relief: 0.27,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.87, mix_space: ColorMixSpace::Paint, blur: 0.3, ..Default::default() },
            ..Default::default()
        }, SecondBrushJoin::Multiply, 1., 1.6, BrushSnapshot {
            shape: BrushShape { flip_x_probability: 0.5, ..along_stroke(0.) },
            ..dry_hairs(LOADED_BRISTLES_NATURAL_TIP_ASSET, 1., 0.04, trailing_grain(WORN_PATCHES_STROKE_TEXTURE, 1.8, 18., 4., 0.025), &[
                when_fast(in_straight_lines(fill(0., 1.), &[[0., 0.], [0.35, 0.], [1., 1.]]), 1500., 2700.),
                in_straight_lines(fill(0., 1.), &[[0., 0.], [0.3, 0.62], [0.6, 1.], [1., 1.]]),
                added(at_random(BrushTarget::ShiftAcross, -0.05, 0.05)),
                added(BrushMapping { sensor: BrushSensor::StrokeRandom, ..between(BrushTarget::ShiftAcross, -0.12, 0.12) }),
            ])
        })),
        P::BristlePaintbrush => BrushSnapshot {
            diameter: 92.,
            color_dynamics: BrushColorDynamics::default(),
            second_color: Some(TipSecondColor { tip: images(&[LOADED_BRISTLES_TIP_ASSET]), strength: 0.8 }),
            ..stamp_brush(P::DoubleLoadedAcrylicFlat)
        },
        P::Mongoose => in_own_frame(|| BrushSnapshot {
            tip: images(&[MUNGRISDALE_R3V1_01_TIP_ASSET, MUNGRISDALE_R3V1_02_TIP_ASSET, MUNGRISDALE_R3V1_03_TIP_ASSET, MUNGRISDALE_R3V1_04_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.028,
            aspect: 0.86,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.6, output_bias: 0.4, curve: BrushCurve { samples: [0., 0.13119932, 0.22065006, 0.29906976, 0.3710877, 0.43869135, 0.5029734, 0.56461847, 0.62409264, 0.68173164, 0.73778796, 0.79245764, 0.845897, 0.8982331, 0.9495713, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.23, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.161, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.86, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 26., output_scale: -0.63, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 0.75, output_scale: -0.02, output_bias: 0.035, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.2, output_bias: -0.1, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: -0.1, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                at_length(between(BrushTarget::Opacity, 1., 0.75), 0.35, 1.2),
                added(within(between(BrushTarget::Opacity, 0.25, 0.), 0.15, 0.45)),
            ]),
            path: BrushPath { spacing_jitter: 0.09, ..Default::default() },
            shape: BrushShape { size_jitter: 0.025, rotation_jitter: 0.012, follow_direction: 1., follow_twist: 1., tilt_gradation: 0.13, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(MUNGRISDALE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.16,
                contact_fill: 1.27,
                interior_streaks: 0.015,
                edge_softness: 0.35,
                texture_width: 1.1,
                spread_with_pressure: 0.12,
                repeat_length: 15.,
                contact_gain: 1.1,
                contact_contrast: 1.15,
                contact_rim_relief: 0.24,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.93, mix_space: ColorMixSpace::Paint, blur: 0.2, ..Default::default() },
            ..Default::default()
        }),
        P::PaintingKnife => in_own_frame(|| paired(turned_by_lean(BrushSnapshot {
            tip: image(PAINTING_KNIFE_R3V2_02_TIP_ASSET),
            diameter: 100.,
            flow: 1.,
            spacing: 0.012,
            aspect: 0.82,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.42, output_bias: 0.58, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.05, output_bias: 0.95, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.168, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.7, output_scale: -0.03, output_bias: 1.03, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 15., output_scale: -0.5, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: 0., output_bias: 0.0003, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.36, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.66, output_bias: 0.52, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.0225, output_bias: 1.0225, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.14, output_bias: -0.07, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.29, output_bias: 0.86, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.09, ..Default::default() },
            shape: BrushShape { size_jitter: 0.021, follow_direction: 1., follow_twist: 1., flip_x_probability: 0.5, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SPOTT_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: 0.13, contact_fill: 1.34,
                edge_softness: 0.088,
                texture_width: 1.16,
                spread_with_pressure: 0.105,
                contact_gain: 1.18,
                contact_contrast: 0.71,
                contact_rim_relief: 0.2,
                contact_rim_fade: 1.,
                repeat_length: 18.,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.7, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }, 0.), SecondBrushJoin::Multiply, 1., 1.7, dry_hairs(FRAYED_FLAT_TIP_ASSET, 2., 0.1, BrushGrain { edge_softness: 0.15, ..pressed_picture(THRUMPTON_STROKE_TEXTURE, 0.55) }, &[
            within(fill(0.15, 1.3), 0., 0.7),
        ]))),
        P::Sumi => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Masks { assets: [SUMI_01_TIP_ASSET, SUMI_02_TIP_ASSET, SUMI_03_TIP_ASSET, SUMI_04_TIP_ASSET, SUMI_05_TIP_ASSET, SUMI_06_TIP_ASSET, SUMI_07_TIP_ASSET, SUMI_08_TIP_ASSET, SUMI_09_TIP_ASSET, SUMI_10_TIP_ASSET, SUMI_11_TIP_ASSET, SUMI_12_TIP_ASSET, SUMI_13_TIP_ASSET, SUMI_14_TIP_ASSET, SUMI_15_TIP_ASSET, SUMI_16_TIP_ASSET].map(AssetId::from).into(), order: BrushTipOrder::Once },
            diameter: 168.,
            flow: 1.,
            spacing: 0.025,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.857, output_bias: 0.473, curve: BrushCurve { samples: [0.20301561, 1., 0.88152933, 0.21696861, 0.12022, 0.122877546, 0.13368483, 0.12572181, 0.1070432, 0.09020067, 0.10473334, 0.11887237, 0.12642406, 0.13908532, 0.22024772, 0.33548734] }, rule: None },
                on_stamps(1, 1, 0, sumi_landing_ink(0.19)),
                on_stamps(4, 4, 0, sumi_landing_ink(0.485)),
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 16000., output_scale: 0.2, output_bias: 0.8, curve: BrushCurve { samples: [1., 0.93333334, 0.72512627, 0.61702913, 0.53333336, 0.46251616, 0.4, 0.34340948, 0.2913236, 0.24281222, 0.19722703, 0.15409483, 0.11305769, 0.073837064, 0.03621118, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.06, output_bias: 0.97, curve: BrushCurve::LINEAR, rule: None },
                on_stamps(5, 5, 0, sumi_landing_ink(0.53)),
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 42., output_scale: 0.972, output_bias: 0.178, curve: BrushCurve { samples: [1., 0.88374484, 0.76748973, 0.46502057, 0.4722222, 0.49279836, 0.24464197, 0.053497944, 0.014403292, 0., 0.010288066, 0.014403292, 0.014403292, 0.014403292, 0.014403292, 0.014403292] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.02, output_scale: 1., output_bias: 0., curve: BrushCurve { samples: [0., 0.068820514, 0.13764103, 0.20646153, 0.27528206, 0.34410256, 0.41292307, 0.4817436, 0.5505641, 0.61975, 0.69125, 0.76275, 0.83425, 0.90575, 0.97725, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 16000., output_scale: 0.15, output_bias: 0.85, curve: BrushCurve { samples: [1., 0.96121264, 0.78769517, 0.68391865, 0.59931034, 0.5252789, 0.45827174, 0.396394, 0.33848825, 0.28378353, 0.23173457, 0.18193838, 0.13408662, 0.08793692, 0.043294523, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.048, output_bias: 0.976, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.115, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 51., output_scale: 0.14720343, output_bias: 0.93279654, curve: BrushCurve { samples: [0.45653442, 0.45653442, 0.45653442, 0.6304434, 0.8152217, 1., 0.43739194, 0., 0.0066051413, 0.034976, 0.04665812, 0.04665812, 0.04665812, 0.04665812, 0.04665812, 0.04665812] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.948, output_bias: 0.052, curve: BrushCurve { samples: [0., 0.048170127, 0.10469631, 0.16487454, 0.22755426, 0.2921623, 0.35834983, 0.42588034, 0.4945823, 0.56432515, 0.63500595, 0.70654136, 0.7788625, 0.85191125, 0.925638, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.15, output_bias: 1., curve: BrushCurve { samples: [1., 0.74, 0.55, 0.63, 0.71, 0.79, 0.87, 0.87, 0.54, 0.24, 0.03, 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 2., output_scale: 0.38183567, output_bias: 0.75, curve: BrushCurve { samples: [0., 0.1864419, 0.45781434, 0.7509936, 0.95174503, 1., 0.9769877, 0.94369155, 0.89143896, 0.8327552, 0.7827174, 0.74312985, 0.7036676, 0.67186254, 0.65549827, 0.6547319] }, rule: None },
                by_stamp(BrushTarget::Spacing, [1.5694, 2.375, 1.1875, 0.2375, 0.2375, 2.375, 2.96875, 2.96875, 2.96875, 2.96875, 3.503125, 3.503125, 3.503125, 3.503125, 2.2919, 1.]),
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1.7, output_scale: 0.7, output_bias: 1., curve: BrushCurve { samples: [0., 0., 0., 1., 1., 1., 1., 1., 0.9611896, 0.84995335, 0.6900879, 0.50555545, 0.32031825, 0.15833846, 0.043578316, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.24, output_bias: 1., curve: BrushCurve { samples: [0.7258065, 0.09677419, 0.09677419, 1., 1., 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainEdgeSoftness, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.902439, output_bias: 0.09756097, curve: BrushCurve { samples: [0., 1., 1., 0., 0., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                sumi_landing_gaps(),
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.618, output_bias: 0.382, curve: BrushCurve { samples: [1., 1., 0.9692557, 0.7491909, 0.26375404, 0., 0.097087376, 0.15210356, 0.26375404, 0.40453073, 0.50970876, 0.72977346, 0.8446602, 0.9288026, 0.98058254, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.75, output_scale: 1.408, output_bias: 0.922, curve: BrushCurve { samples: [0.055397727, 1., 0.765625, 0.43892047, 0.20454545, 0.07741477, 0.019886363, 0., 0.012073863, 0.048295453, 0.09090909, 0.140625, 0.1796875, 0.16477273, 0.10369318, 0.055397727] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 5.7, output_bias: 1., curve: BrushCurve { samples: [0.13333334, 0., 0., 0.9649123, 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::ScatterAcross, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.099, output_bias: 0., curve: BrushCurve { samples: [0., 0., 0., 1., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                on_stamps(1, 1, 27, added(BrushMapping { sensor: BrushSensor::Random, ..pressure(BrushTarget::Rotation, 0.1001165, 0.1798835, 1.) })),
                on_stamps(4, 5, 27, added(BrushMapping { sensor: BrushSensor::Random, ..pressure(BrushTarget::Rotation, 1.6029144, 7.8861, 1.) })),
            ]),
            path: BrushPath { jitter_across: 0.003, fade_steps: LANDING_STEPS, ..Default::default() },
            shape: BrushShape { size_jitter: 0.007, follow_direction: 1., ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SUMI_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contrast: 0.025,
                contact_fill: 1.8,
                edge_softness: 0.123,
                texture_width: 1.14,
                repeat_length: 38.25,
                contact_gain: 4.,
                contact_rim_relief: 1.38,
                contact_rim_fade: 0.105,
                paper_tooth: 0.12,
                ..Default::default()
            }),
            ..Default::default()
        }),
        P::FlyingWhite => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Masks { assets: [DRY_INK_TUFTS_TIP_ASSET, DRY_INK_SWEEP_TIP_ASSET].map(AssetId::from).into(), order: BrushTipOrder::Once },
            diameter: 168.,
            flow: 1.,
            spacing: 0.034,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.941, output_bias: 0.059, curve: BrushCurve { samples: [0., 0.063762, 0.129649, 0.193411, 0.255048, 0.31881, 0.384697, 0.450584, 0.516472, 0.583422, 0.651435, 0.721573, 0.790648, 0.859724, 0.929862, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 16000., output_scale: 0.15, output_bias: 0.85, curve: BrushCurve { samples: [1., 0.9612126, 0.7876952, 0.6839187, 0.5993103, 0.5252789, 0.4582717, 0.396394, 0.3384883, 0.2837835, 0.2317346, 0.1819384, 0.1340866, 0.0879369, 0.0432945, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.115, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1.15, output_scale: 0.173, output_bias: 0.88, curve: BrushCurve { samples: [0., 0.219653, 0.427746, 0.635838, 0.809249, 0.924855, 0.982659, 1., 0.982659, 0.924855, 0.861272, 0.809249, 0.751445, 0.722543, 0.705202, 0.693642] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.255, output_bias: 0.745, curve: BrushCurve { samples: [1., 0.960784, 0.843137, 0.607843, 0.254902, 0., 0.058824, 0.176471, 0.294118, 0.411765, 0.647059, 0.784314, 0.862745, 0.941176, 0.968627, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.084, output_scale: 1., output_bias: 0., curve: BrushCurve { samples: [0., 0.0688205, 0.137641, 0.2064615, 0.2752821, 0.3441026, 0.4129231, 0.4817436, 0.5505641, 0.61975, 0.69125, 0.76275, 0.83425, 0.90575, 0.97725, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.914, output_bias: 0.626, curve: BrushCurve { samples: [0.824945, 0.824945, 0.715536, 0.387309, 0.199125, 0.124726, 0.055799, 0.015317, 0., 0.006565, 0.027352, 0.082057, 0.178337, 0.370897, 0.612691, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 23., output_scale: 0.6, output_bias: 0.4, curve: BrushCurve { samples: [1., 0.976667, 0.743333, 0.588333, 0.465, 0.366667, 0.296667, 0.193333, 0.086667, 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.88, output_scale: 0.78, output_bias: 0.22, curve: BrushCurve { samples: [0., 0.310256, 0.4, 0.501282, 0.615385, 0.724359, 0.801282, 0.867949, 0.923077, 0.967949, 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 4800., output_scale: 0.51, output_bias: 0.49, curve: BrushCurve { samples: [1., 0.947059, 0.884314, 0.780392, 0.656863, 0.533333, 0.4, 0.307843, 0.217647, 0.160784, 0.117647, 0.086275, 0.058824, 0.039216, 0.019608, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.13, output_bias: 0.935, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.16, output_bias: 0.92, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.81, output_bias: 0., curve: BrushCurve { samples: [1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.29, output_bias: -0.145, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { jitter_across: 0.003, fade_steps: 15, ..Default::default() },
            shape: BrushShape { size_jitter: 0.007, follow_direction: 1., ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(DRY_INK_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.227,
                contrast: 0.025,
                interior_streaks: 0.05,
                edge_softness: 0.176,
                texture_width: 1.078,
                repeat_length: 31.25,
                contact_gain: 4.,
                contact_rim_relief: 1.12,
                contact_rim_fade: 0.105,
                paper_tooth: 0.34,
                ..Default::default()
            }),
            ..Default::default()
        }),
        P::WetSumi => in_own_frame(|| pulled_along_lean(BrushSnapshot {
            shape: BrushShape { size_jitter: 0.009, ..Default::default() },
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                edge_softness: 0.853, texture_width: 1.08, contact_contrast: 0.54, contact_rim_relief: 0.62, contact_rim_fade: 0.39, paper_tooth: 0.032,
                ..ink_stroke(WET_SUMI_STROKE_TEXTURE, 1.366, 36.)
            }),
            ..ink_tuft(image(WET_SUMI_TIP_ASSET), 104., 90., [0.123, 1.055], &[soft_tail(), turned_per_stroke(5.)])
        })),
        P::SplitEdgeSumi => in_own_frame(|| pulled_along_lean(BrushSnapshot {
            shape: BrushShape { size_jitter: 0.013, ..Default::default() },
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                edge_softness: 0.892, texture_width: 1.145, contact_contrast: 0.846, contact_rim_relief: 0.62, contact_rim_fade: 0.39, paper_tooth: 0.13,
                start_at_stroke_start: true,
                ..ink_stroke(SPLIT_EDGE_SUMI_STROKE_TEXTURE, 1.314, 36.)
            }),
            ..ink_tuft(image(SPLIT_EDGE_SUMI_TIP_ASSET), 105., 90., [0.138, 1.095], &[
                within(pressure(BrushTarget::Opacity, 0.79, 1., 1.), 0.05, 0.42), soft_tail(), turned_per_stroke(6.),
            ])
        })),
        P::GrainySumi => in_own_frame(|| pulled_along_lean(BrushSnapshot {
            spacing: 0.018,
            path: BrushPath { jitter_across: 0.005, ..Default::default() },
            shape: BrushShape { size_jitter: 0.033, ..Default::default() },
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                edge_softness: 1., texture_width: 1.08, contact_contrast: 0.65, contact_rim_relief: 0.466, contact_rim_fade: 0.39, paper_tooth: 0.169,
                ..ink_stroke(GRAINY_SUMI_STROKE_TEXTURE, 1.488, 36.)
            }),
            ..ink_tuft(image(GRAINY_SUMI_TIP_ASSET), 92., 90., [0.145, 1.13], &[soft_tail(), turned_per_stroke(6.)])
        })),
        P::SplinterSumi => in_own_frame(|| pulled_along_lean(BrushSnapshot {
            grain: Some(BrushGrain { contact_rim_relief: 0.7, contact_rim_fade: 0.1, paper_tooth: 0.1, ..ink_stroke(SUMI_STROKE_TEXTURE, 1.1, 30.) }),
            ..landing_tuft(SPLINTER_SUMI_TOUCH_TIP_ASSET, SPLINTER_SUMI_TIP_ASSET, 98., 90., 0.86, &[
                within(pressure(BrushTarget::GrainFillGaps, 2., 1., 1.), 0.2, 0.45),
            ])
        })),
        P::SplayedSumi => in_own_frame(|| pulled_along_lean(BrushSnapshot {
            spacing: 0.018,
            grain: Some(BrushGrain {
                contact_gain: 1., contact_contrast: 0.91, contact_rim_relief: 0.951, contact_rim_fade: 0.1, paper_tooth: 0.37,
                ..ink_stroke(SPLAYED_SUMI_STROKE_TEXTURE, 1.065, 22.)
            }),
            ..ink_tuft(image(SPLAYED_SUMI_TIP_ASSET), 100., 90., [0.123, 1.025], &[
                turned_per_stroke(4.),
                BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::GrainTextureWidth, 0.65, 1.35, 1.) },
            ])
        })),
        P::FadingWash => in_own_frame(|| paired(BrushSnapshot {
            spacing: 0.052,
            path: BrushPath { jitter_across: 0.008, ..Default::default() },
            shape: tufts(0., 0.027),
            rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, ..Default::default() },
            grain: Some(BrushGrain {
                placement: GrainPlacement::CanvasFixed, scale: 0.563, offset_jitter: true, interior_streaks: 0.91, edge_softness: 0.715,
                contact_contrast: 0.56, contact_rim_relief: 0.72, contact_rim_fade: 0.89,
                ..ink_stroke(FADING_WASH_STROKE_TEXTURE, 1.035, 8.)
            }),
            ..ink_tuft(image(FADING_WASH_TIP_ASSET), 126., 90., [0.101, 1.11], &[
                BrushMapping {
                    curve: BrushCurve { samples: [0.56, 0., 0.017, 0.2725, 0.528, 0.6125, 0.697, 0.7815, 0.866, 0.89025, 0.9145, 0.93875, 0.963, 0.975333, 0.987667, 1.] },
                    ..along_length(BrushTarget::Opacity, 1., 0.228, 2.85)
                },
                along_length(BrushTarget::GrainInteriorStreaks, 1., 0.51, 2.45),
            ])
        }, SecondBrushJoin::Multiply, 1., 1.35, dry_hairs(FRAYED_FLAT_TIP_ASSET, 2.2, 0.04, trailing_grain(WORN_PATCHES_STROKE_TEXTURE, 1.1, 12., 4., 0.5), &[
            at_length(between(BrushTarget::Aspect, 1. / 2.2, 1.), 0.1, 0.8), over_length(fill(1., 0.7), 6.), fill(0.6, 1.5),
        ]))),
        P::SplitLiner => in_own_frame(|| BrushSnapshot {
            tip: image(SPLIT_LINER_TIP_ASSET),
            diameter: 27.,
            flow: 1.,
            spacing: 0.025,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([size(0.09, 1.), within(pressure(BrushTarget::GrainFillGaps, 4., 1., 1.), 0.03, 0.25)]),
            path: BrushPath { jitter_across: 0.003, ..Default::default() },
            shape: tufts(0., 0.007),
            grain: Some(BrushGrain { contact_rim_relief: 0.6, contact_rim_fade: 0.105, ..ink_stroke(SUMI_STROKE_TEXTURE, 0.9, 50.) }),
            ..Default::default()
        }),
        P::BandedInk => in_own_frame(|| BrushSnapshot {
            shape: along_stroke(0.),
            grain: Some(BrushGrain { contact_rim_relief: 0.7, contact_rim_fade: 0.1, paper_tooth: 0.3, ..ink_stroke(BANDED_INK_STROKE_TEXTURE, 0.7, 20.) }),
            ..landing_tuft(BANDED_INK_TOUCH_TIP_ASSET, BANDED_INK_TIP_ASSET, 96., 90., 0.94, &[])
        }),
        P::InkSplash => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                INK_SPLASH_NATURAL_01_TIP_ASSET, INK_SPLASH_NATURAL_02_TIP_ASSET, INK_SPLASH_NATURAL_03_TIP_ASSET,
                INK_SPLASH_NATURAL_04_TIP_ASSET, INK_SPLASH_NATURAL_05_TIP_ASSET, INK_SPLASH_NATURAL_06_TIP_ASSET,
            ]),
            diameter: 185.,
            flow: 1.,
            spacing: 0.55,
            shape: BrushShape { size_jitter: 0.42, ..tumbling() },
            path: BrushPath { scatter_radial: true, ..scattered(0.24, 0.22) },
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() },
            mappings: Arc::from([size(0.5, 1.), added(speed(BrushTarget::ScatterAlong, 0., 0.16, [120., 600.]))]),
            ..Default::default()
        }),
        P::TeaGouacheWash => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                GOUACHE_FILBERT_FULL_01_TIP_ASSET, GOUACHE_FILBERT_FULL_02_TIP_ASSET,
                GOUACHE_FILBERT_FULL_03_TIP_ASSET, GOUACHE_FILBERT_FULL_04_TIP_ASSET,
            ]),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 0.75,
            opacity: 0.65,
            spacing: 0.085,
            shape: BrushShape { flip_x_probability: 0.5, ..tufts(0.005, 0.012) },
            color_dynamics: BrushColorDynamics { stamp_hue_jitter: 0.006, stamp_lightness_jitter: 0.019, ..Default::default() },
            grain: surface("rough", Subtract, 0.47, 0.6, -0.02, 1.1),
            rendering: BrushRendering {
                alpha_threshold: 0.27,
                wet_edge: 0.4,
                ..Default::default()
            },
            mappings: Arc::from([size(0.69, 1.), flow(0.59, 1., 0.7), pressure(BrushTarget::GrainDepth, 1., 0.72, 1.)]),
            wet_mix: BrushWetMix { dilution: 0.56, pull: 0.25, charge_depletion: 0.012, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::CoffeeGouacheWash => in_own_frame(|| {
            let tea = stamp_brush(P::TeaGouacheWash);
            BrushSnapshot {
                flow: 0.86,
                opacity: 0.81,
                spacing: 0.082,
                grain: surface("rough", Subtract, 0.56, 0.57, 0.045, 1.1),
                rendering: BrushRendering { wet_edge: 0.2, ..tea.rendering },
                wet_mix: BrushWetMix { dilution: 0.3, charge_depletion: 0.021, ..tea.wet_mix },
                ..tea
            }
        }),
        P::SoftLayeredGouache => in_own_frame(|| paired(BrushSnapshot {
            tip: images(&[SOFT_LAYERED_GOUACHE_R3V2_01_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_02_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_03_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_04_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.032,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.45, output_bias: 0.55, curve: BrushCurve { samples: [0., 0.114584796, 0.19950372, 0.27594593, 0.34735614, 0.41524366, 0.48044977, 0.54350734, 0.60478216, 0.6645398, 0.72298115, 0.78026325, 0.8365117, 0.8918292, 0.9463013, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.1, output_bias: 0.9, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.21, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.147, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.85, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 32., output_scale: -0.49, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 0.75, output_scale: -0.06, output_bias: 0.08, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.36, output_bias: 0.64, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.12, output_bias: -0.06, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.84, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.027, rotation_jitter: 0.011, follow_direction: 1., follow_twist: 1., tilt_gradation: 0.13, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SOFT_LAYERED_GOUACHE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                scale: 1.15,
                brightness: -0.16,
                contact_fill: 1.43,
                interior_streaks: 0.02,
                edge_softness: 0.145,
                texture_width: 1.38,
                spread_with_pressure: 0.12,
                repeat_length: 14.,
                contact_gain: 1.25,
                contact_contrast: 1.3,
                contact_rim_relief: 0.23,
                contact_rim_fade: 0.2,
                ..Default::default()
            }),
            rendering: BrushRendering { alpha_threshold: 0.72, ..Default::default() },
            wet_mix: BrushWetMix { pull: 0.12, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }, SecondBrushJoin::Multiply, 0.8, 1.35, dry_hairs(FRAYED_FLAT_TIP_ASSET, 2., 0.05, BrushGrain { paper_tooth: 0.7, ..trailing_grain(SOFT_LAYERED_GOUACHE_STROKE_TEXTURE, 1.8, 7., 4., 0.45) }, &[
            at_length(between(BrushTarget::Aspect, 0.5, 1.), 0.1, 0.8),
            when_fast(in_straight_lines(fill(0., 1.), &[[0., 0.], [0.8, 0.3], [1., 1.]]), 1500., 2700.),
            in_straight_lines(within(fill(0., 1.6), 0.1, 0.9), &[[0., 0.], [0.4, 0.29], [0.6, 0.29], [0.8, 0.43], [1., 1.]]),
            within(between(BrushTarget::GrainTextureWidth, 0.7, 1.), 0.1, 0.7),
        ]))),
        P::DoubleLoadedAcrylicFlat => in_own_frame(|| BrushSnapshot {
            tip: images(&[DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_01_TIP_ASSET, DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_02_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.032,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.44, output_bias: 0.56, curve: BrushCurve { samples: [0., 0.10564386, 0.18780154, 0.26293895, 0.33385205, 0.40178096, 0.4674227, 0.5312215, 0.5934839, 0.65443355, 0.71424013, 0.77303684, 0.8309305, 0.8880087, 0.94434464, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.36, output_bias: 0.64, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.14, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.7, output_scale: -0.06, output_bias: 1.06, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 27., output_scale: -0.48, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.045, output_bias: 0.045, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.26, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.49, output_bias: 0.56, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.045, output_bias: 1.045, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.25, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.022, rotation_jitter: 0.008, follow_direction: 1., follow_twist: 1., tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(DOUBLE_LOADED_ACRYLIC_FLAT_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                scale: 0.88,
                brightness: -0.085,
                contact_fill: 1.47,
                interior_streaks: 0.045,
                edge_softness: 0.115,
                texture_width: 1.48,
                spread_with_pressure: 0.11,
                repeat_length: 14.,
                contact_gain: 1.25,
                contact_contrast: 1.3,
                contact_rim_relief: 0.21,
                ..Default::default()
            }),
            color_dynamics: BrushColorDynamics { secondary_color_rgba_linear: [1., 0.51, 0.025, 1.], ..Default::default() },
            rendering: BrushRendering { alpha_threshold: 0.36, ..Default::default() },
            wet_mix: BrushWetMix { pull: 0.12, mix_space: ColorMixSpace::Paint, ..Default::default() },
            second_color: Some(TipSecondColor { tip: images(&[DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_COLOR_01_TIP_ASSET]), ..Default::default() }),
            ..Default::default()
        }),
        P::ScatteredGouache => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                GOUACHE_R3_UNEQUAL_TUFT_1_01_TIP_ASSET, GOUACHE_R3_UNEQUAL_TUFT_2_01_TIP_ASSET,
                GOUACHE_R3_UNEQUAL_TUFT_3_01_TIP_ASSET, GOUACHE_R3_UNEQUAL_TUFT_4_01_TIP_ASSET,
            ]),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.31,
            shape: BrushShape { flip_x_probability: 0.5, ..tufts(0.32, 0.19) },
            path: BrushPath { jitter_along: 0.16, jitter_across: 0.2, ..Default::default() },
            color_dynamics: BrushColorDynamics { stamp_hue_jitter: 0.003, stamp_lightness_jitter: 0.002, ..Default::default() },
            grain: Some(BrushGrain {
                brightness: 0.09, contrast: 0.18, edge_softness: 0.17, contact_rim_relief: 0.4, contact_rim_fade: 0.98,
                ..contact_paper("handmade_paper", 0.48)
            }),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.52, ..Default::default() },
            mappings: Arc::from([size(0.37, 1.), flow(0.98, 1., 1.)]),
            wet_mix: BrushWetMix { mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::AcrylicFan => in_own_frame(|| paired(BrushSnapshot {
            tip: images(&[
                ACRYLIC_FAN_NATURAL_01_TIP_ASSET, ACRYLIC_FAN_NATURAL_02_TIP_ASSET,
                FAN_PHYSICAL_R2_01_TIP_ASSET, FAN_PHYSICAL_R2_02_TIP_ASSET,
            ]),
            diameter: 110.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.04,
            shape: BrushShape { flip_x_probability: 0.5, ..tufts(0.025, 0.12) },
            path: BrushPath { jitter_along: 0.038, jitter_across: 0.04, spacing_jitter: 0.65, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(DRY_INK_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                texture_width: 0.85,
                repeat_length: 64.,
                brightness: 0.025,
                contact_fill: 0.925,
                contact_gain: 3.08,
                contact_contrast: 0.96,
                edge_softness: 0.225,
                contact_rim_relief: 0.26,
                contact_rim_fade: 0.97,
                ..Default::default()
            }),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.16, ..Default::default() },
            mappings: Arc::from([size(0.43, 1.), flow(0.9, 1., 1.12), at_length(between(BrushTarget::Aspect, 1., 0.58), 0.15, 0.7)]),
            wet_mix: BrushWetMix { mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }, SecondBrushJoin::Multiply, 1., 1.5, BrushSnapshot {
            shape: BrushShape { flip_x_probability: 0.5, ..along_stroke(0.02) },
            ..dry_hairs(LOADED_BRISTLES_NATURAL_TIP_ASSET, 1., 0.035, trailing_grain(WORN_PATCHES_STROKE_TEXTURE, 0.8, 12., 2.5, 0.1), &[fill(0.2, 1.05)])
        })),
        P::BristleDab => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_01_TIP_ASSET, OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_02_TIP_ASSET,
                OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_03_TIP_ASSET, OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_04_TIP_ASSET,
            ]),
            diameter: 82.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.34,
            shape: BrushShape { flip_x_probability: 0.5, ..tufts(0.98, 0.31) },
            path: BrushPath { jitter_across: 0.1, ..Default::default() },
            grain: Some(BrushGrain {
                brightness: -0.026, contrast: 0.08, contact_fill: 0.95, edge_softness: 0.16, contact_rim_relief: 0.49,
                ..contact_paper("rough", 0.265)
            }),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.36, ..Default::default() },
            mappings: Arc::from([size(0.38, 1.), flow(0.92, 1., 1.)]),
            wet_mix: oil_load(0.65, 0.003, 0.94, 0.025),
            ..Default::default()
        }),
        P::OilFineRound => in_own_frame(|| BrushSnapshot {
            tip: images(&[OIL_FINE_ROUND_NATURAL_01_TIP_ASSET, OIL_FINE_ROUND_NATURAL_02_TIP_ASSET]),
            diameter: 22.,
            aspect: 0.82,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.068,
            shape: tufts(0.005, 0.012),
            path: BrushPath { spacing_offset_px: 0.86, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SUMI_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                texture_width: 0.97,
                repeat_length: 54.,
                brightness: 0.061,
                contact_fill: 1.24,
                contact_gain: 4.,
                edge_softness: 0.18,
                contact_rim_relief: 0.76,
                contact_rim_fade: 1.,
                ..Default::default()
            }),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.18, ..Default::default() },
            mappings: Arc::from([
                pressure(BrushTarget::Diameter, 0.1, 1., 0.87),
                flow(0.86, 1., 1.),
                BrushMapping {
                    sensor: BrushSensor::StrokeDistance,
                    input_min: 130.,
                    input_max: 550.,
                    ..pressure(BrushTarget::Diameter, 1., 0.57, 1.3)
                },
            ]),
            wet_mix: oil_load(0.7, 0.005, 0.92, 0.),
            ..Default::default()
        }),
        P::OilGlaze => in_own_frame(|| BrushSnapshot {
            tip: images(&[OIL_GLAZE_NATURAL_01_TIP_ASSET, OIL_GLAZE_NATURAL_02_TIP_ASSET]),
            diameter: 110.,
            angle_radians: FRAC_PI_2,
            flow: 0.84,
            opacity: 0.4,
            spacing: 0.03,
            shape: tufts(0.005, 0.009),
            grain: surface("rough", GrainBlendMode::Multiply, 0.015, 0.53, 0.18, 0.38),
            rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, alpha_threshold: 0.202381, ..Default::default() },
            mappings: Arc::from([
                size(0.45, 1.),
                flow(0.62, 1., 1.),
                BrushMapping {
                    curve: BrushCurve { samples: [0., 0.02, 0.07, 0.13, 0.22, 0.34, 0.46, 0.58, 0.69, 0.79, 0.88, 0.94, 0.98, 1., 1., 1.] },
                    ..pressure(BrushTarget::Opacity, 0.12, 1., 1.)
                },
            ]),
            wet_mix: BrushWetMix { dilution: 0.11, ..oil_load(0.87, 0.007, 0.94, 0.04) },
            ..Default::default()
        }),
        P::HeavySplash => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                HEAVY_SPLASH_NATURAL_01_TIP_ASSET, HEAVY_SPLASH_NATURAL_02_TIP_ASSET, HEAVY_SPLASH_NATURAL_03_TIP_ASSET,
                HEAVY_SPLASH_NATURAL_04_TIP_ASSET, HEAVY_SPLASH_NATURAL_05_TIP_ASSET, HEAVY_SPLASH_NATURAL_06_TIP_ASSET,
                HEAVY_SPLASH_NATURAL_07_TIP_ASSET,
            ]),
            diameter: 132.,
            hardness: 1.,
            flow: 1.,
            spacing: 0.58,
            grain: spray_dust(),
            shape: flipped(1., 0.48),
            path: BrushPath { jitter_along: 0.36, jitter_across: 0.38, spacing_jitter: 0.44, ..Default::default() },
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() },
            mappings: Arc::from([
                pressure(BrushTarget::Diameter, 0.5, 1.08, 1.05),
                pressure(BrushTarget::Spacing, 1.8, 0.75, 0.85),
            ]),
            ..Default::default()
        }),
        P::FlicksFlecks => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                FLICKS_FLECKS_NATURAL_01_TIP_ASSET, FLICKS_FLECKS_NATURAL_02_TIP_ASSET, FLICKS_FLECKS_NATURAL_03_TIP_ASSET,
                FLICKS_FLECKS_NATURAL_04_TIP_ASSET, FLICKS_FLECKS_NATURAL_05_TIP_ASSET, FLICKS_FLECKS_NATURAL_06_TIP_ASSET,
                FLICKS_FLECKS_NATURAL_07_TIP_ASSET, FLICKS_FLECKS_NATURAL_08_TIP_ASSET,
            ]),
            diameter: 112.,
            hardness: 1.,
            flow: 0.98,
            opacity: 0.98,
            spacing: 0.3,
            grain: spray_dust(),
            shape: BrushShape { flip_y_probability: 0.5, ..tufts(0.14, 0.46) },
            path: scattered(0.28, 0.36),
            mappings: Arc::from([
                size(0.58, 1.06),
                pressure(BrushTarget::Spacing, 1.75, 0.7, 0.85),
                BrushMapping { sensor: BrushSensor::Speed, input_max: 1500., ..pressure(BrushTarget::Diameter, 0.8, 1.2, 0.95) },
            ]),
            ..Default::default()
        }),
        P::SeaSponge => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                SEA_SPONGE_HEIGHT_01_TIP_ASSET, SEA_SPONGE_HEIGHT_02_TIP_ASSET, SEA_SPONGE_HEIGHT_03_TIP_ASSET,
                SEA_SPONGE_HEIGHT_04_TIP_ASSET, SEA_SPONGE_HEIGHT_05_TIP_ASSET, SEA_SPONGE_HEIGHT_06_TIP_ASSET,
                SEA_SPONGE_HEIGHT_07_TIP_ASSET, SEA_SPONGE_HEIGHT_08B_TIP_ASSET,
            ]),
            diameter: 110.,
            aspect: 0.92,
            hardness: 1.,
            flow: 1.,
            opacity: 0.94,
            spacing: 0.26,
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                edge_softness: 0.9, contact_fill: 2.6, contact_gain: 1.35, contact_contrast: 0.45, contact_rim_relief: 1.2, contact_rim_fade: 0.12,
                ..pressed_paper("rough", 1.)
            }),
            shape: flipped(1., 0.34),
            path: scattered(0.16, 0.24),
            mappings: Arc::from([size(0.62, 1.06), between(BrushTarget::Flow, 0.95, 1.), within(between(BrushTarget::GrainFillGaps, 1.3, 1.), 0.2, 0.62)]),
            ..Default::default()
        }),
        P::ToothbrushSpray => in_own_frame(|| {
            let drops = BrushTipImage {
                when: Vec::new(),
                weight: 0.5,
                rules: Arc::from([within(between(BrushTarget::Diameter, 0.6, 1.), 0.4, 0.75), at_random(BrushTarget::Diameter, 0.85, 1.25)]),
            };
            BrushSnapshot {
                tip: images(&[
                    TOOTHBRUSH_MIST_01_TIP_ASSET, TOOTHBRUSH_MIST_02_TIP_ASSET, TOOTHBRUSH_MIST_03_TIP_ASSET,
                    TOOTHBRUSH_MIST_04_TIP_ASSET, TOOTHBRUSH_MIST_05_TIP_ASSET, TOOTHBRUSH_MIST_06_TIP_ASSET,
                    TOOTHBRUSH_MIST_DROPS_01_TIP_ASSET, TOOTHBRUSH_MIST_DROPS_02_TIP_ASSET, TOOTHBRUSH_MIST_DROPS_03_TIP_ASSET,
                    TOOTHBRUSH_MIST_DROPS_04_TIP_ASSET, TOOTHBRUSH_MIST_DROPS_05_TIP_ASSET,
                ]),
                tip_images: picked_by([1.; 6]).iter().cloned().chain(vec![drops; 5]).collect(),
                diameter: 135.,
                hardness: 1.,
                flow: 1.,
                spacing: 0.24,
                grain: spray_dust(),
                shape: flipped(1., 0.28),
                path: BrushPath { jitter_along: 0.14, ..scattered(0.17, 0.12) },
                mappings: Arc::from([
                    size(0.64, 1.06), within(between(BrushTarget::Flow, 0.38, 1.), 0.3, 0.7),
                    in_straight_lines(
                        between(BrushTarget::Spacing, 0.725, 1.365),
                        &[[0., 1.], [0.42, 0.9391], [0.57, 0.1828], [0.66, 0.1109], [0.79, 0.05], [1., 0.]],
                    ),
                ]),
                ..Default::default()
            }
        }),
        P::MistyGrain => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                AIRBRUSH_MISTY_GRAIN_01_TIP_ASSET, AIRBRUSH_MISTY_GRAIN_02_TIP_ASSET,
                AIRBRUSH_MISTY_GRAIN_03_TIP_ASSET, AIRBRUSH_MISTY_GRAIN_04_TIP_ASSET,
            ]),
            color_rgba_linear: [0.04, 0.12, 0.42, 1.],
            diameter: 118.,
            hardness: 1.,
            flow: 0.42,
            opacity: 0.94,
            spacing: 0.145,
            seed: 0x4149_5242,
            grain: surface("coarse_sanded", GrainBlendMode::Multiply, 0.14, 0.48, 0.08, 1.15),
            shape: flipped(1., 0.),
            path: BrushPath { continuous_rate_hz: 18., ..Default::default() },
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.4, 1.04, 1.05), flow(0.24, 1., 1.22)]),
            ..Default::default()
        }),
        P::PaintMarkerChisel => in_own_frame(|| turned_by_lean(BrushSnapshot {
            tip: image(CHISEL_FELT_TIP_ASSET),
            diameter: 56.,
            aspect: 3.,
            angle_radians: -0.7,
            hardness: 0.99,
            flow: 1.,
            spacing: 0.025,
            shape: BrushShape { follow_twist: 1., ..Default::default() },
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.62, 1., 0.7), flow(0.85, 1., 1.), tilt(BrushTarget::Aspect, 1., 0.78)]),
            ..Default::default()
        }, 90.)),
        P::CharcoalDust => in_own_frame(|| {
            let grains = BrushSnapshot {
                tip: images(&[
                    C5_NATURAL_GRAIN_01_TIP_ASSET, C5_NATURAL_GRAIN_02_TIP_ASSET, C5_NATURAL_GRAIN_03_TIP_ASSET,
                    C5_NATURAL_GRAIN_04_TIP_ASSET, C5_NATURAL_GRAIN_05_TIP_ASSET,
                ]),
                diameter: 8.5,
                flow: 0.97,
                spacing: 2.,
                grain: surface("ingres", GrainBlendMode::Multiply, 0.18, 0., 0., 1.),
                ..loose_grains(10, 12., [3.51, 4.5], &[at_random(BrushTarget::Diameter, 0.3, 0.95)])
            };
            let powder = [TOOTHBRUSH_MIST_01_TIP_ASSET, TOOTHBRUSH_MIST_03_TIP_ASSET, TOOTHBRUSH_MIST_05_TIP_ASSET, TOOTHBRUSH_MIST_DROPS_01_TIP_ASSET];
            let crumbs = dust_bed(&powder, 0.2, [0.3, 0.35], [[0.5, 1.1], [0.35, 1.], [0.65, 1.]]);
            paired(grains, SecondBrushJoin::Normal, 1., 7., crumbs)
        }),
        P::PastelStipple => in_own_frame(|| {
            let chips = BrushSnapshot {
                tip: images(&[
                    PA5_NATURAL_GRAIN_01_TIP_ASSET, PA5_NATURAL_GRAIN_02_TIP_ASSET, PA5_NATURAL_GRAIN_03_TIP_ASSET,
                    PA5_NATURAL_GRAIN_04_TIP_ASSET, PA5_NATURAL_GRAIN_05_TIP_ASSET, PA5_NATURAL_GRAIN_06_TIP_ASSET,
                    PA5_NATURAL_GRAIN_07_TIP_ASSET,
                ]),
                diameter: 13.,
                flow: 0.98,
                spacing: 1.8,
                grain: surface("pastel_paper", GrainBlendMode::Multiply, 0.1, 0., 0., 1.),
                ..loose_grains(5, 9., [1.72, 2.2], &[])
            };
            let dust = dust_bed(&[SPATTER_01_TIP_ASSET, SEA_SPONGE_NATURAL_01_TIP_ASSET], 0.9, [0.4, 0.5], [[0.35, 1.1], [0.3, 0.9], [0.6, 1.]]);
            paired(chips, SecondBrushJoin::Normal, 1., 3.6, dust)
        }),
        P::KneadedEraser => in_own_frame(|| BrushSnapshot {
            tip: image(KNEADED_ERASER_TIP_ASSET),
            diameter: 120.,
            spacing: 0.171,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Opacity, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.919, output_bias: 0.012, curve: BrushCurve { samples: [0., 0.254, 0.508, 0.762, 0.8236667, 0.88533336, 0.947, 0.89566666, 0.84433335, 0.793, 0.763, 0.733, 0.703, 0.75766665, 0.81233335, 0.867] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 8., output_scale: -0.041, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Multiply, input_min: 0., input_max: 8., output_scale: 0.37, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.194, output_bias: 1.156, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::GrainEdgeSoftness, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.55, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.75, output_bias: -0.35, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: -0.836, output_bias: 1.36, curve: BrushCurve { samples: [0., 0.124, 0.248, 0.372, 0.314, 0.256, 0.198, 0.14033334, 0.082666665, 0.025, 0.119666666, 0.21433334, 0.309, 0.48066667, 0.6523333, 0.824] }, rule: None },
            ]),
            shape: BrushShape { follow_direction: 0.92, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(KNEADED_ERASER_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                interior_streaks: 0.362,
                edge_softness: 0.49,
                texture_width: 1.438,
                repeat_length: 16.,
                contact_contrast: 0.414,
                contact_rim_relief: 0.394,
                contact_rim_fade: 0.996,
                paper_tooth: 0.252,
                ..Default::default()
            }),
            ..textured_eraser()
        }),
        P::Scrape => in_own_frame(|| BrushSnapshot {
            tip: image(SCRAPE_TIP_ASSET),
            diameter: 90.,
            spacing: 0.019,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.99, output_bias: 0.01, curve: BrushCurve { samples: [0., 0.006666667, 0.013333334, 0.02, 0.17733334, 0.33466667, 0.492, 0.588, 0.684, 0.78, 0.783, 0.789, 0.798, 0.827, 0.876, 0.935] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.391, output_bias: 0.609, curve: BrushCurve { samples: [0., 0.08, 0.16, 0.24, 0.35333332, 0.46666667, 0.58, 0.69366664, 0.80733335, 0.921, 0.93233335, 0.94366664, 0.955, 0.97, 0.985, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.38, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: -0.35, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
            ]),
            shape: BrushShape { follow_direction: 1., ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(SCRAPE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 0.79,
                interior_streaks: 0.019,
                edge_softness: 0.097,
                texture_width: 1.11,
                repeat_length: 16.,
                contact_contrast: 1.42,
                contact_rim_relief: 0.345,
                contact_rim_fade: 0.24,
                paper_tooth: 0.126,
                ..Default::default()
            }),
            ..textured_eraser()
        }),
        P::TornPaper => in_own_frame(|| BrushSnapshot {
            tip: image(TORN_PAPER_TIP_ASSET),
            diameter: 160.,
            spacing: 0.024,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: -1.75, output_bias: 2.75, curve: BrushCurve { samples: [0., 0.052333333, 0.104666665, 0.157, 0.16533333, 0.17366667, 0.182, 0.341, 0.5, 0.659, 0.73433334, 0.8096667, 0.885, 0.92333335, 0.96166664, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.101, output_bias: 1.299, curve: BrushCurve::LINEAR, rule: None },
            ]),
            shape: BrushShape { follow_direction: 1., ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(TORN_PAPER_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 0.61,
                interior_streaks: 0.497,
                edge_softness: 0.999,
                texture_width: 1.125,
                repeat_length: 16.64,
                contact_contrast: 1.28,
                contact_rim_relief: 0.151,
                contact_rim_fade: 0.162,
                paper_tooth: 0.013,
                ..Default::default()
            }),
            ..textured_eraser()
        }),
        P::PaperTowel => in_own_frame(|| paired(BrushSnapshot {
            tip: image(PAPER_TOWEL_TIP_ASSET),
            diameter: 180.,
            opacity: 0.66,
            spacing: 0.04,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.5, output_bias: 0.5, curve: BrushCurve { samples: [0., 0.186667, 0.373333, 0.56, 0.64, 0.72, 0.8, 0.866667, 0.933333, 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.67, output_scale: 0.4, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Opacity, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.484, output_bias: 0., curve: BrushCurve { samples: [0., 0.025, 0.05, 0.075, 0.094697, 0.114394, 0.134091, 0.153788, 0.173485, 0.193182, 0.225, 0.256818, 0.288636, 0.525758, 0.762879, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.169, output_bias: 0.966, curve: BrushCurve { samples: [1., 1., 1., 1., 0.824458, 0.648915, 0.473373, 0.382643, 0.291913, 0.201183, 0.18146, 0.161736, 0.142012, 0.094675, 0.047337, 0.] }, rule: None },
            ]),
            path: BrushPath { jitter_across: 0.052, ..Default::default() },
            shape: BrushShape { rotation_jitter: 0.105, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(PAPER_TOWEL_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 0.55,
                interior_streaks: 0.56,
                edge_softness: 0.52,
                texture_width: 3.,
                repeat_length: 24.,
                repeat_across: true,
                contact_contrast: 1.02,
                contact_rim_relief: 0.06,
                contact_rim_fade: 0.98,
                paper_tooth: 0.15,
                ..Default::default()
            }),
            ..textured_eraser()
        }, SecondBrushJoin::LinearHeight, 1., 1.05, BrushSnapshot {
            tip: image(CRUMBLED_DISC_TIP_ASSET),
            spacing: 0.42,
            shape: tumbling(),
            rendering: strongest_stamp(),
            grain: tooth("handmade_paper", GrainBlendMode::Multiply, 1., 0.2).map(|grain| BrushGrain { scale: 1.8, ..grain }),
            mappings: Arc::from([]),
            ..full_flow()
        })),
        P::Halftone => in_own_frame(|| BrushSnapshot {
            diameter: 90.,
            hardness: 0.35,
            spacing: 0.08,
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                invert: true, contrast: -0.5, brightness: -0.1, edge_softness: 0.018, contact_rim_relief: 0.5,
                ..pressed_picture(DOT_SCREEN_STROKE_TEXTURE, 0.07)
            }),
            mappings: Arc::from([fill(0., 0.8)]),
            ..full_flow()
        }),
        P::Flint => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                PA5_NATURAL_GRAIN_01_TIP_ASSET, PA5_NATURAL_GRAIN_02_TIP_ASSET, PA5_NATURAL_GRAIN_03_TIP_ASSET,
                PA5_NATURAL_GRAIN_04_TIP_ASSET, PA5_NATURAL_GRAIN_05_TIP_ASSET, PA5_NATURAL_GRAIN_06_TIP_ASSET,
                PA5_NATURAL_GRAIN_07_TIP_ASSET,
            ]),
            diameter: 90.,
            spacing: 0.4,
            path: BrushPath { jitter_across: 0.3, spacing_jitter: 0.4, ..Default::default() },
            shape: BrushShape { flip_x_probability: 0.5, rotation_jitter: 0.5, size_jitter: 0.6, ..Default::default() },
            color_dynamics: BrushColorDynamics { stamp_lightness_jitter: 0.2, ..Default::default() },
            grain: Some(BrushGrain {
                contact_fill: 1.9, edge_softness: 0.7, contact_gain: 4., contact_contrast: 0.95, contact_rim_relief: 0.95, contact_rim_fade: 1.,
                ..pressed_paper("rough", 0.5)
            }),
            mappings: Arc::from([between(BrushTarget::Diameter, 0.45, 1.)]),
            ..full_flow()
        }),
        P::CrumblingCharcoal => in_own_frame(|| {
            let stick = BrushSnapshot {
                tip: image(INK_CRUMBS_TIP_ASSET),
                diameter: 70.,
                spacing: 0.09,
                shape: tumbling(),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    edge_softness: 0.2, contact_contrast: 1.3, contact_rim_relief: 1., contact_rim_fade: 0.4, ..pressed_paper("cold_press", 0.5)
                }),
                mappings: Arc::from([leaning(BrushTarget::Diameter, 1.6), fill(0.2, 1.1), leaning(BrushTarget::GrainFillGaps, 0.6)]),
                ..full_flow()
            };
            paired(stick, SecondBrushJoin::Normal, 1., 1.35, BrushSnapshot {
                tip: image(CHARCOAL_FLAKES_TIP_ASSET),
                spacing: 0.3,
                path: BrushPath { jitter_across: 0.08, ..Default::default() },
                shape: BrushShape { size_jitter: 0.3, ..tumbling() },
                mappings: Arc::from([leaning(BrushTarget::Diameter, 1.6), between(BrushTarget::Flow, 0.3, 1.)]),
                ..full_flow()
            })
        }),
        P::Crosshatch => in_own_frame(|| {
            let lines = |degrees: f32, weight| BrushSnapshot {
                diameter: 90.,
                hardness: 0.55,
                spacing: 0.08,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    rotation_radians: degrees.to_radians(), brightness: -0.35, edge_softness: 0.15, contact_contrast: 1.3, contact_rim_relief: 0.6,
                    ..pressed_picture(FINE_DRAG_STROKE_TEXTURE, 0.55)
                }),
                mappings: Arc::from([weight]),
                ..full_flow()
            };
            paired(lines(35., fill(0.1, 0.8)), SecondBrushJoin::Normal, 1., 0.95, lines(-48., within(fill(0., 0.75), 0.81, 0.98)))
        }),
        P::Hatching => in_own_frame(|| BrushSnapshot {
            tip: images(&[PEN_STROKE_01_TIP_ASSET, PEN_STROKE_02_TIP_ASSET]),
            tip_images: picked_by([0.5, 1.5]),
            diameter: 50.,
            spacing: 0.15,
            angle_radians: 30_f32.to_radians(),
            path: BrushPath { jitter_across: 0.07, spacing_jitter: 0.3, ..Default::default() },
            shape: BrushShape { flip_x_probability: 0.5, initial_direction: true, ..tufts(0.015, 0.28) },
            grain: Some(BrushGrain {
                contact_fill: 1.6, edge_softness: 0.15, contact_contrast: 0.7, contact_rim_relief: 0.3, contact_rim_fade: 0.6,
                ..pressed_paper("cold_press", 0.35)
            }),
            mappings: Arc::from([
                between(BrushTarget::Diameter, 0.45, 1.), leaning(BrushTarget::Diameter, 1.5), speed(BrushTarget::Spacing, 1., 1.6, [200., 2500.]),
                fill(0.75, 1.), leaning(BrushTarget::GrainFillGaps, 0.6),
            ]),
            ..full_flow()
        }),
        P::PaintRoller => in_own_frame(|| {
            let loaded = [
                [0., 0.], [0.05, 0.], [0.1, 0.], [0.15, 0.], [0.2, 0.], [0.25, 0.], [0.3, 0.], [0.35, 0.033], [0.4, 0.056], [0.45, 0.1], [0.5, 0.135],
                [0.55, 0.163], [0.6, 0.206], [0.65, 0.242], [0.7, 0.289], [0.75, 0.404], [0.8, 0.548], [0.85, 0.608], [0.9, 0.862], [0.95, 0.946], [1., 1.],
            ];
            let roller = BrushSnapshot {
                tip: images(&[ROLLER_PRINT_01_TIP_ASSET, ROLLER_PRINT_02_TIP_ASSET]),
                diameter: 120.,
                spacing: 0.06,
                shape: BrushShape { flip_y_probability: 0.5, ..along_stroke(0.) },
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    edge_softness: 0.1, contact_contrast: 1.2, contact_rim_relief: 0.6, ..pressed_picture(WORN_NAP_STROKE_TEXTURE, 0.6)
                }),
                mappings: Arc::from([
                    drawn(fill(0., 0.97), &loaded),
                    drawn(along_length(BrushTarget::GrainFillGaps, 1., 0.35, 14.), &[[0., 0.], [0.2, 0.35], [0.5, 0.7], [1., 1.]]),
                ]),
                ..full_flow()
            };
            paired(roller, SecondBrushJoin::LinearBurn, 1., 1., BrushSnapshot {
                tip: image(POROUS_GOUACHE_TIP_ASSET),
                spacing: 0.3,
                path: BrushPath { jitter_across: 0.2, ..Default::default() },
                shape: BrushShape { flip_x_probability: 0.5, ..tumbling() },
                grain: Some(BrushGrain { contact_fill: 1.4, edge_softness: 0.2, ..pressed_paper("concrete", 0.8) }),
                mappings: Arc::from([between(BrushTarget::Flow, 0.8, 1.)]),
                ..full_flow()
            })
        }),
        P::Mistley => in_own_frame(|| {
            let veil = BrushSnapshot {
                diameter: 110.,
                hardness: 0.,
                flow: 0.12,
                spacing: 0.2,
                path: BrushPath { jitter_across: 0.06, fade_steps: 1, ..Default::default() },
                shape: BrushShape { size_jitter: 0.3, ..Default::default() },
                mappings: Arc::from([
                    between(BrushTarget::Diameter, 0.7, 1.), from_stamp_to_stamp(1., 5., between(BrushTarget::Flow, 0., 1.)), between(BrushTarget::Flow, 0.15, 1.),
                ]),
                ..full_flow()
            };
            paired(veil, SecondBrushJoin::Normal, 1., 1.1, BrushSnapshot {
                tip: image(TORN_BLOOM_TIP_ASSET),
                flow: 0.2,
                spacing: 0.25,
                path: BrushPath { jitter_across: 0.16, ..Default::default() },
                shape: BrushShape { flip_x_probability: 0.5, size_jitter: 0.5, ..tumbling() },
                mappings: Arc::from([between(BrushTarget::Flow, 0.2, 1.)]),
                ..full_flow()
            })
        }),
        P::Inkpen => in_own_frame(|| {
            let nib = BrushSnapshot {
                tip: image(STREAKED_INK_TIP_ASSET),
                diameter: 42.,
                spacing: 0.05,
                shape: tufts(0., 0.1),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    contact_fill: 1.4, edge_softness: 0.15, contact_contrast: 0.55, contact_rim_relief: 0.5, contact_rim_fade: 0.5,
                    ..pressed_paper("cold_press", 0.35)
                }),
                mappings: Arc::from([between(BrushTarget::Diameter, 0.2, 1.)]),
                ..full_flow()
            };
            paired(nib, SecondBrushJoin::Normal, 1., 2., BrushSnapshot {
                tip: images(&[INK_SPIT_01_TIP_ASSET, INK_SPIT_02_TIP_ASSET, INK_SPIT_03_TIP_ASSET]),
                spacing: 0.8,
                angle_radians: 30_f32.to_radians(),
                path: BrushPath { jitter_across: 0.08, spacing_jitter: 0.9, ..Default::default() },
                shape: BrushShape { follow_direction: 1., ..flipped(0.5, 0.6) },
                mappings: Arc::from([
                    within(between(BrushTarget::Diameter, 0.4, 1.), 0.6, 1.), within(between(BrushTarget::Flow, 0., 1.), 0.93, 0.97),
                ]),
                ..full_flow()
            })
        }),
        P::BlackboardChalk => in_own_frame(|| {
            let stick = BrushSnapshot {
                tip: image(CHALK_DUST_TIP_ASSET),
                diameter: 44.,
                flow: 0.9,
                spacing: 0.08,
                angle_radians: FRAC_PI_2,
                shape: BrushShape { follow_direction: 1., ..flipped(0.04, 0.) },
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { edge_softness: 0.4, contact_contrast: 1.1, ..pressed_paper("sanded_pastel", 0.6) }),
                mappings: Arc::from([
                    between(BrushTarget::Diameter, 0.8, 1.), leaning(BrushTarget::Diameter, 1.7),
                    between(BrushTarget::Flow, 0.25, 1.), leaning(BrushTarget::Flow, 0.6), fill(0.5, 1.2),
                ]),
                ..full_flow()
            };
            paired(stick, SecondBrushJoin::LinearLight, 1., 1.2, BrushSnapshot {
                hardness: 1.,
                spacing: 0.1717,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { placement: GrainPlacement::PerStroke, contrast: 0.2, scale: 0.45, ..presets::fixed_paper_grain("cold_press", 1.) }),
                mappings: Arc::from([leaning(BrushTarget::Diameter, 1.7), between(BrushTarget::Flow, 0.6, 1.)]),
                ..full_flow()
            })
        }),
        P::FlakySpray => in_own_frame(|| {
            let grit = |mode, scale| Some(BrushGrain { mode, ..printed_picture(PASTEL_GRIT_STROKE_TEXTURE, scale) });
            let core = BrushSnapshot {
                tip: image(DUSTY_CORE_TIP_ASSET),
                diameter: 90.,
                flow: 0.95,
                spacing: 0.16,
                path: BrushPath { jitter_across: 0.08, continuous_rate_hz: 12., fade_steps: 1, ..Default::default() },
                shape: BrushShape { flip_x_probability: 0.5, size_jitter: 0.15, ..tumbling() },
                grain: grit(LinearHeight, 0.45),
                mappings: Arc::from([
                    between(BrushTarget::Diameter, 1.15, 1.), leaning(BrushTarget::Diameter, 1.5),
                    from_stamp_to_stamp(1., 2., between(BrushTarget::Flow, 0.45, 0.28)), between(BrushTarget::Flow, 0.2, 1.), leaning(BrushTarget::Flow, 0.6),
                ]),
                ..full_flow()
            };
            paired(core, SecondBrushJoin::Normal, 1., 1.85, BrushSnapshot {
                hardness: 0.,
                flow: 0.9,
                spacing: 0.54,
                path: BrushPath { fade_steps: 1, ..Default::default() },
                grain: grit(Height, 1.3),
                mappings: Arc::from([
                    leaning(BrushTarget::Diameter, 1.3), from_stamp_to_stamp(1., 2., between(BrushTarget::Flow, 0.23, 0.52)), between(BrushTarget::Flow, 0.45, 1.),
                ]),
                ..full_flow()
            })
        }),
        P::PavementChalk => in_own_frame(|| {
            let stick = BrushSnapshot {
                tip: images(&[CHALK_END_01_TIP_ASSET, CHALK_END_02_TIP_ASSET]),
                diameter: 70.,
                aspect: 1.14,
                spacing: 0.06,
                path: BrushPath { jitter_across: 0.03, ..Default::default() },
                shape: BrushShape { flip_y_probability: 0.5, ..tufts(0.2, 0.08) },
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { edge_softness: 0.35, contact_contrast: 1.3, contact_rim_relief: 0.5, ..pressed_paper("sand", 1.2) }),
                mappings: Arc::from([
                    between(BrushTarget::Diameter, 0.85, 1.), leaning(BrushTarget::Diameter, 1.4), fill(0.65, 1.4), leaning(BrushTarget::GrainFillGaps, 0.6),
                ]),
                ..full_flow()
            };
            paired(stick, SecondBrushJoin::LinearLight, 1., 1.2, BrushSnapshot {
                hardness: 1.,
                spacing: 0.18,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { contrast: 0.2, contact_fill: 1.3, edge_softness: 0.6, contact_contrast: 1.4, ..pressed_paper("torchon", 0.9) }),
                mappings: Arc::from([leaning(BrushTarget::Diameter, 1.4), fill(0.75, 1.05)]),
                ..full_flow()
            })
        }),
        P::ParallelLines => in_own_frame(|| BrushSnapshot {
            tip: image(FLAT_CHARCOAL_TIP_ASSET),
            diameter: 70.,
            spacing: 0.05,
            shape: along_stroke(0.),
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                placement: GrainPlacement::FollowsStroke, texture_width: 0.74, repeat_length: 6., brightness: -0.24, edge_softness: 0.15, contact_rim_relief: 0.,
                ..pressed_picture(RULED_LINES_STROKE_TEXTURE, 1.)
            }),
            mappings: Arc::from([drawn(fill(0., 0.78), &[
                [0., 0.], [0.267, 0.], [0.3, 0.0667], [0.35, 0.1571], [0.4, 0.2385], [0.5, 0.3846], [0.6, 0.5179], [0.7, 0.644], [0.8, 0.7654], [0.9, 0.8838], [1., 1.],
            ])]),
            ..full_flow()
        }),
        P::Worstead => in_own_frame(|| {
            let cloth = BrushSnapshot {
                tip: image(CRUMBLED_DISC_TIP_ASSET),
                diameter: 90.,
                spacing: 0.1,
                shape: tufts(0.03, 0.08),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    edge_softness: 0.45, contact_rim_relief: 1.2, contact_rim_fade: 1., ..pressed_picture(WORN_THREADS_STROKE_TEXTURE, 1.1)
                }),
                mappings: Arc::from([fill(0.15, 1.35), leaning(BrushTarget::GrainFillGaps, 0.35)]),
                ..full_flow()
            };
            paired(cloth, SecondBrushJoin::LinearLight, 0.7, 1.25, BrushSnapshot {
                hardness: 1.,
                spacing: 0.136,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { contrast: 0.1, ..printed_picture(DIAGONAL_WEAVE_STROKE_TEXTURE, 0.65) }),
                mappings: Arc::from([]),
                ..full_flow()
            })
        }),
        P::Leafield => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                LEAF_01_TIP_ASSET, LEAF_02_TIP_ASSET, LEAF_03_TIP_ASSET,
                GOUACHE_R3_UNEQUAL_TUFT_1_01_TIP_ASSET, GOUACHE_R3_UNEQUAL_TUFT_2_01_TIP_ASSET, GOUACHE_R3_UNEQUAL_TUFT_3_01_TIP_ASSET,
            ]),
            tip_images: picked_by([0.2, 0.7, 2., 0.6, 0.6, 0.6]),
            diameter: 70.,
            spacing: 0.12,
            path: BrushPath { jitter_along: 0.12, spacing_jitter: 0.6, ..Default::default() },
            shape: BrushShape { flip_x_probability: 0.5, size_jitter: 0.5, ..tumbling() },
            color_dynamics: BrushColorDynamics { stamp_lightness_jitter: 0.16, stamp_hue_jitter: 0.025, ..Default::default() },
            grain: Some(BrushGrain {
                contact_fill: 1.2, edge_softness: 0.15, contact_contrast: 0.8, contact_rim_relief: 0.3, contact_rim_fade: 0.6,
                ..pressed_paper("cold_press", 0.5)
            }),
            mappings: Arc::from([
                between(BrushTarget::Diameter, 0.3, 0.75), always(BrushTarget::ScatterAcross, 0.3), between(BrushTarget::ScatterAcross, 0.4, 1.),
                leaning(BrushTarget::ScatterAcross, 2.), fill(0.75, 1.),
            ]),
            ..full_flow()
        }),
        P::Rake => in_own_frame(|| {
            let strands = |brush: BrushSnapshot, grain: BrushGrain, thickness: BrushMapping, own: Vec<BrushMapping>| BrushSnapshot {
                angle_radians: FRAC_PI_2,
                shape: along_stroke(0.),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { placement: GrainPlacement::FollowsStroke, brightness: 0.06, edge_softness: 0.15, contact_gain: 4., contact_rim_relief: 0.4, ..grain }),
                mappings: [
                    thickness, between(BrushTarget::Diameter, 0.12, 1.), leaning(BrushTarget::Diameter, 1.55), within(flow(0.2, 1., 1.), 0., 0.3),
                    within(pressure(BrushTarget::GrainFillGaps, 5., 1., 0.5), 0., 0.25), leaning(BrushTarget::GrainFillGaps, 0.35),
                    within(between(BrushTarget::GrainEdgeSoftness, 5., 1.), 0.4, 1.),
                ].into_iter().chain(own).collect(),
                ..brush
            };
            let hairs = pressed_picture(HAIR_RUN_STROKE_TEXTURE, 1.);
            let lock = BrushSnapshot { tip: image(RAKE_LOCK_TIP_ASSET), diameter: 60., aspect: 0.6, spacing: 0.055, ..full_flow() };
            let lock = strands(lock, BrushGrain { texture_width: 1.3, repeat_length: 24., contact_rim_fade: 0.3, ..hairs.clone() },
                wandering(BrushTarget::Diameter, 0.55, 1., [
                    0.729, 0.494, 0.33, 0.343, 0.464, 0.526, 0.436, 0.256, 0.124, 0.106, 0.152, 0.198, 0.263, 0.426, 0.697, 0.947, 1., 0.8, 0.477, 0.23, 0.157,
                    0.191, 0.218, 0.208, 0.225, 0.316, 0.427, 0.455, 0.384, 0.328, 0.42, 0.656, 0.876, 0.905, 0.716, 0.438, 0.222, 0.109, 0.044, 0., 0.033, 0.212,
                    0.497, 0.728, 0.763, 0.619, 0.462, 0.437, 0.538,
                ]), vec![fill(0.65, 1.2)]);
            let taper = BrushTaper { mode: TaperMode::Auto, ..Default::default() };
            let marks = BrushSnapshot { tip: image(RAKE_MARKS_TIP_ASSET), spacing: 0.07, taper, ..full_flow() };
            paired(lock, SecondBrushJoin::Normal, 1., 0.85, strands(marks, BrushGrain { texture_width: 1.1, repeat_length: 20., contact_fill: 0.8, ..hairs },
                wandering(BrushTarget::Diameter, 0.5, 1., [
                    0., 0.052, 0.228, 0.378, 0.437, 0.461, 0.519, 0.599, 0.625, 0.571, 0.512, 0.549, 0.676, 0.764, 0.678, 0.422, 0.144, 0.008, 0.048, 0.179, 0.31,
                    0.437, 0.602, 0.786, 0.885, 0.807, 0.59, 0.39, 0.342, 0.43, 0.516, 0.482, 0.347, 0.227, 0.199, 0.237, 0.276, 0.314, 0.424, 0.645, 0.893, 1.,
                    0.873, 0.586, 0.322, 0.205, 0.213, 0.245, 0.249,
                ]), vec![leaning(BrushTarget::ShiftAcross, 1.5), added(wandering(BrushTarget::ShiftAcross, -0.28, 0.28, [
                    0.846, 1., 0.956, 0.78, 0.594, 0.446, 0.296, 0.128, 0.024, 0.1, 0.365, 0.671, 0.831, 0.785, 0.65, 0.585, 0.637, 0.718, 0.722, 0.648, 0.576,
                    0.546, 0.496, 0.347, 0.13, 0., 0.102, 0.414, 0.757, 0.946, 0.946, 0.857, 0.775, 0.699, 0.571, 0.397, 0.278, 0.306, 0.444, 0.539, 0.476, 0.307,
                    0.202, 0.288, 0.524, 0.758, 0.882, 0.909, 0.905,
                ]))]))
        }),
        P::BroadCharcoal => in_own_frame(|| turned_by_lean(BrushSnapshot {
            tip: image(CHARCOAL_SIDE_TIP_ASSET),
            diameter: 90.,
            spacing: 0.045,
            angle_radians: -FRAC_PI_2,
            shape: tufts(0., 0.015),
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                edge_softness: 0.25, contact_gain: 1.6, contact_rim_relief: 1.1, contact_rim_fade: 0.3, ..pressed_picture(CHARCOAL_TOOTH_STROKE_TEXTURE, 0.35)
            }),
            mappings: Arc::from([leaning(BrushTarget::Diameter, 1.35), fill(0.45, 1.3), leaning(BrushTarget::GrainFillGaps, 0.75),
                added(wandering(BrushTarget::Rotation, -2.5_f64.to_radians(), 2.5_f64.to_radians(), [
                    0.5, 0.57, 0.7, 0.84, 0.93, 0.95, 0.87, 0.72, 0.54, 0.4, 0.33, 0.34, 0.4, 0.45, 0.43, 0.34, 0.21, 0.09, 0.03, 0.06, 0.19,
                    0.38, 0.57, 0.7, 0.75, 0.72, 0.65, 0.6, 0.62, 0.71, 0.84, 0.95, 1., 0.95, 0.81, 0.62, 0.44, 0.31, 0.25, 0.24, 0.25, 0.23,
                    0.17, 0.1, 0.06, 0.1, 0.22, 0.38, 0.5,
                ]))]),
            ..full_flow()
        }, 0.)),
        P::PorousGouache => in_own_frame(|| {
            let dabs = BrushSnapshot {
                tip: images(&[GOUACHE_DAB_TIP_ASSET, TORN_PIGMENT_TIP_ASSET]),
                diameter: 70.,
                spacing: 0.08,
                shape: BrushShape { follow_direction: 1., ..flipped(0.08, 0.1) },
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { edge_softness: 0.6, contact_rim_relief: 0.6, contact_rim_fade: 0.3, ..pressed_paper("cold_press", 0.7) }),
                mappings: Arc::from([between(BrushTarget::Diameter, 0.7, 1.), fill(0.5, 1.7), leaning(BrushTarget::GrainFillGaps, 0.35)]),
                ..full_flow()
            };
            paired(dabs, SecondBrushJoin::LinearLight, 1., 1.3, BrushSnapshot {
                tip: image(POROUS_GOUACHE_TIP_ASSET),
                flow: 0.72,
                spacing: 0.12,
                path: BrushPath { jitter_across: 0.04, jitter_along: 0.04, ..Default::default() },
                shape: BrushShape { flip_x_probability: 0.5, size_jitter: 0.3, ..tumbling() },
                mappings: Arc::from([between(BrushTarget::Flow, 0.6, 1.)]),
                ..full_flow()
            })
        }),
        P::GranulatingWash => in_own_frame(|| {
            let wash = BrushSnapshot {
                tip: image(WASH_PUDDLE_2_TIP_ASSET),
                diameter: 90.,
                opacity: 0.72,
                spacing: 0.22,
                path: BrushPath { spacing_jitter: 0.15, ..Default::default() },
                shape: BrushShape { rotation_jitter: 0.035, ..Default::default() },
                rendering: BrushRendering { wet_edge: 0.3, ..strongest_stamp() },
                grain: Some(BrushGrain {
                    contact_fill: 0.7, brightness: 0.1, edge_softness: 0.6, contact_contrast: 1.1, contact_rim_relief: 0.75, contact_rim_fade: 0.6,
                    ..pressed_picture(PIGMENT_POOLS_STROKE_TEXTURE, 1.3)
                }),
                mappings: Arc::from([
                    leaning(BrushTarget::Diameter, 1.35), fill(0.55, 1.15), turned_per_stroke(180.),
                    BrushMapping { sensor: BrushSensor::StrokeRandom, ..between(BrushTarget::Aspect, 0.96, 1.04) },
                    at_length(between(BrushTarget::Spacing, 0.2, 1.), 0., 0.35),
                ]),
                ..full_flow()
            };
            paired(wash, SecondBrushJoin::Multiply, 1., 1.2, BrushSnapshot {
                hardness: 1.,
                spacing: 0.25,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { depth: 0.7, brightness: 0.45, contrast: 0.2, ..printed_picture(GRIT_IN_POOLS_STROKE_TEXTURE, 1.1) }),
                mappings: Arc::from([leaning(BrushTarget::Diameter, 1.35), between(BrushTarget::Flow, 0.6, 1.)]),
                ..full_flow()
            })
        }),
        P::DraggedCharcoal => in_own_frame(|| {
            let drag = BrushSnapshot {
                tip: image(WORN_STICK_2_TIP_ASSET),
                diameter: 90.,
                spacing: 0.05,
                shape: along_stroke(0.012),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    contact_gain: 1., contact_fill: 0.76, edge_softness: 1., contact_contrast: 0.95, contact_rim_relief: 0.65, contact_rim_fade: 0.5,
                    ..running_picture(DRAG_LANES_2_STROKE_TEXTURE, 1.15, 12.)
                }),
                mappings: Arc::from([
                    leaning(BrushTarget::Diameter, 1.4), at_speed(fill(1., 0.6), 800., 4000.), fill(1.2, 2.9),
                    over_length(fill(1.35, 0.65), 7.), leaning(BrushTarget::GrainFillGaps, 0.7),
                    at_length(fill(1.8, 1.), 0.1, 0.6), turned_per_stroke(12.),
                ]),
                ..full_flow()
            };
            paired(drag, SecondBrushJoin::LinearLight, 1., 1.25, BrushSnapshot {
                hardness: 1.,
                spacing: 0.2,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { placement: GrainPlacement::CanvasFixed, ..printed_picture(DRAG_PAPER_STROKE_TEXTURE, 0.5) }),
                mappings: Arc::from([
                    leaning(BrushTarget::Diameter, 1.4), within(between(BrushTarget::Flow, 0.76, 1.), 0.38, 0.62),
                    within(between(BrushTarget::GrainDepth, 1., 0.62), 0.62, 1.),
                ]),
                ..full_flow()
            })
        }),
        P::CurlingSmoke => in_own_frame(|| BrushSnapshot {
            tip: images(&[SMOKE_CURL_01_TIP_ASSET, SMOKE_CURL_02_TIP_ASSET, SMOKE_CURL_03_TIP_ASSET]),
            diameter: 160.,
            flow: 0.35,
            spacing: 0.22,
            path: BrushPath { jitter_across: 0.12, spacing_jitter: 0.4, ..Default::default() },
            shape: BrushShape { flip_y_probability: 0.5, ..tufts(0.1, 0.35) },
            mappings: Arc::from([between(BrushTarget::Diameter, 0.55, 1.), between(BrushTarget::Flow, 0.15, 1.)]),
            ..full_flow()
        }),
        P::WaterMarker => in_own_frame(|| {
            let ink = BrushSnapshot {
                tip: image(WORN_NIB_TIP_ASSET),
                diameter: 52.,
                stamp_opacity: 0.76,
                flow: 1.,
                spacing: 0.069,
                shape: along_stroke(0.),
                rendering: marker_ink(),
                grain: Some(BrushGrain {
                    contact_fill: 1.5, contact_contrast: 0.7, edge_softness: 1., contact_rim_relief: 0.12, contact_rim_fade: 0.04,
                    ..running_picture(INK_FILM_STROKE_TEXTURE, 1.1, 11.)
                }),
                mappings: Arc::from([between(BrushTarget::Diameter, 0.6, 1.), at_speed(fill(1., 0.75), 900., 4500.), within(fill(1.7, 1.), 0.12, 0.26)]),
                ..Default::default()
            };
            let (start, lift) = (2.434077, 6.0851927);
            let lifting = |target, light, heavy, range: [f32; 2]| after_start(within(between(target, light, heavy), range[0], range[1]), start, lift);
            paired(ink, SecondBrushJoin::ColorDodge, 1., 0.493, BrushSnapshot {
                tip: image(LONG_SLAB_TIP_ASSET),
                flow: 0.62,
                aspect: 0.29,
                spacing: 0.15,
                shape: along_stroke(0.),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    placement: GrainPlacement::FollowsStroke, texture_width: 1.8052739, repeat_length: 18.255579, ..printed_picture(INK_POOLS_STROKE_TEXTURE, 1.)
                }),
                mappings: Arc::from([
                    lifting(BrushTarget::Diameter, 0.62, 1., [0.42, 0.7]), between(BrushTarget::Diameter, 0.6, 1.),
                    lifting(BrushTarget::Flow, 0.75, 1., [0.16, 0.42]), at_speed(between(BrushTarget::Flow, 1.12, 0.6), 250., 1900.),
                    lifting(BrushTarget::GrainDepth, 0.1, 1., [0.16, 0.42]), at_length(between(BrushTarget::GrainDepth, 0.7, 1.), 0.7099391, 2.8397565),
                    added(lifting(BrushTarget::ShiftAlong, 1.2235818, 0., [0.42, 0.7])),
                    added(at_length(between(BrushTarget::ShiftAlong, -0.53549695, 0.), 0., 1.2170385)),
                    added(lifting(BrushTarget::ShiftAcross, 1.112347, 0., [0.42, 0.7])),
                    added(at_length(between(BrushTarget::ShiftAcross, 0.60851926, 0.), 0.40567952, 3.4482758)),
                ]),
                ..full_flow()
            })
        }),
        P::DryScript => in_own_frame(|| {
            let press = drawn(between(BrushTarget::Diameter, 0.04, 1.), &[[0., 0.], [0.125, 0.], [0.4, 0.3], [0.7, 0.7], [1., 1.]]);
            let ink = BrushSnapshot {
                tip: image(RAGGED_DAB_TIP_ASSET),
                diameter: 40.,
                spacing: 0.075,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    contact_gain: 4., contact_contrast: 0.8, edge_softness: 0.4, contact_rim_relief: 0.35, contact_rim_fade: 0.05,
                    ..pressed_picture(VINE_TOOTH_STROKE_TEXTURE, 0.35)
                }),
                mappings: Arc::from([press.clone(), fill(4., 1.25)]),
                ..full_flow()
            };
            paired(ink, SecondBrushJoin::Difference, 1., 0.36, BrushSnapshot {
                tip: image(SOFT_SLAB_TIP_ASSET),
                aspect: 0.3,
                spacing: 0.22,
                shape: along_stroke(0.),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { edge_softness: 0.16, contact_rim_relief: 0., ..running_picture(SPLIT_HAIRS_STROKE_TEXTURE, 2.3888888, 30.555555) }),
                mappings: Arc::from([
                    press, at_speed(fill(1., 1.08), 700., 3200.), at_length(fill(0., 0.92), 1.9444444, 7.2222223), within(fill(0.1, 1.), 0.35, 0.9),
                ]),
                ..full_flow()
            })
        }),
        P::WornHalftone => in_own_frame(|| {
            let screen = |hardness, spacing, texture, scale, softness, relief, gaps| BrushSnapshot {
                hardness,
                spacing,
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { contact_gain: 4., edge_softness: softness, contact_rim_relief: relief, ..pressed_picture(texture, scale) }),
                mappings: Arc::from([between(BrushTarget::Diameter, 0.7, 1.), gaps]),
                ..full_flow()
            };
            let dots = BrushSnapshot { diameter: 120., ..screen(0.35, 0.1, WORN_DOTS_STROKE_TEXTURE, 0.5, 0.1, 0.6, fill(0., 0.82)) };
            paired(dots, SecondBrushJoin::Multiply, 1., 1.05, screen(1., 0.14, SCUFFS_STROKE_TEXTURE, 1.35, 0.05, 0., fill(0.84, 0.97)))
        }),
        P::DryFlat => in_own_frame(|| {
            let spent = |full, empty, widths| drawn(over_length(fill(full, empty), widths), &[[0., 0.], [0.1, 0.], [0.3, 0.42], [0.6, 0.74], [1., 1.]]);
            let tufts = BrushSnapshot {
                tip: image(SPLAYED_TUFTS_TIP_ASSET),
                diameter: 97.,
                aspect: 0.34,
                spacing: 0.085,
                shape: along_stroke(0.),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain {
                    edge_softness: 0.16, contact_rim_relief: 0.8, contact_rim_fade: 0.05, ..running_picture(DRY_TUFTS_STROKE_TEXTURE, 2.853, 6.9279)
                }),
                mappings: Arc::from([
                    between(BrushTarget::Diameter, 0.43299, 0.43299), at_speed(fill(1., 0.72), 900., 4000.),
                    after_start(within(fill(0.3, 1.), 0.12, 0.5), 1.299, 3.8969), within(fill(2.4, 1.), 0.12, 0.27),
                    spent(1.14, 0.12, 9.5259), leaning(BrushTarget::GrainFillGaps, 0.6),
                ]),
                ..full_flow()
            };
            paired(tufts, SecondBrushJoin::Multiply, 1., 0.39922, BrushSnapshot {
                tip: image(SLAB_TIP_ASSET),
                aspect: 0.28,
                spacing: 0.12,
                shape: along_stroke(0.),
                rendering: strongest_stamp(),
                grain: Some(BrushGrain { contact_gain: 4., edge_softness: 0.3, contact_rim_relief: 0., ..pressed_picture(VINE_TOOTH_STROKE_TEXTURE, 0.32) }),
                mappings: Arc::from([spent(3., 0.7, 22.)]),
                ..full_flow()
            })
        }),
        P::CharcoalVeil => in_own_frame(|| turned_by_lean(BrushSnapshot {
            tip: image(VINE_STICK_TIP_ASSET),
            diameter: 150.,
            stamp_opacity: 0.66,
            spacing: 0.1,
            shape: along_stroke(0.),
            rendering: strongest_stamp(),
            grain: Some(BrushGrain {
                contact_gain: 4., contact_contrast: 0.8, edge_softness: 0.95, contact_rim_relief: 0.72, contact_rim_fade: 0.05,
                ..pressed_picture(VEIL_TOOTH_STROKE_TEXTURE, 0.26)
            }),
            mappings: Arc::from([between(BrushTarget::Diameter, 0.75, 1.), fill(0.3, 1.15)]),
            ..full_flow()
        }, -90.)),
        _ => unreachable!("not an image-tip brush"),
    }
}
