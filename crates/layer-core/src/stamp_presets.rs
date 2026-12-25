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

fn images(assets: &[&str]) -> BrushTip {
    BrushTip::Masks { assets: assets.iter().copied().map(AssetId::from).collect(), order: BrushTipOrder::Random }
}

fn surface(texture: &str, mode: GrainBlendMode, depth: f32, contrast: f32, brightness: f32, scale: f32) -> Option<BrushGrain> {
    Some(BrushGrain { mode, contrast, brightness, scale, ..presets::fixed_paper_grain(texture, depth) })
}

fn contact_paper(texture: &str, scale: f32) -> BrushGrain {
    BrushGrain {
        mode: GrainBlendMode::Contact, scale, rotation_radians: 0.23, contact_gain: 4., contact_rim_fade: 1.,
        ..presets::fixed_paper_grain(texture, 1.)
    }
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

fn along_length(target: BrushTarget, start: f32, end: f32, diameters: f32) -> BrushMapping {
    BrushMapping { sensor: BrushSensor::StrokeDiameters, ..within(pressure(target, start, end, 1.), 0., diameters) }
}

fn turned_per_stroke(degrees: f32) -> BrushMapping {
    added(BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::Rotation, -degrees.to_radians(), degrees.to_radians(), 1.) })
}

const LANDING_HOLD: f32 = 256.;

fn landing_steps(target: BrushTarget, first: f32, after: [f32; 2]) -> BrushMapping {
    let (low, high) = (first.min(after[0]), first.max(after[1]));
    let curve = BrushCurve { samples: std::array::from_fn(|step| {
        let value = if step == 0 { first } else { after[0] + (after[1] - after[0]) * (step - 1) as f32 / 14. };
        (value - low) / (high - low)
    }) };
    BrushMapping { sensor: BrushSensor::FadeSteps, curve, ..pressure(target, low, high, 1.) }
}

fn landing_only(target: BrushTarget, kept: f32, rules: &[BrushMapping]) -> Vec<BrushMapping> {
    [&[landing_steps(target, kept, [LANDING_HOLD; 2])], rules, &[landing_steps(target, 1., [LANDING_HOLD.recip(); 2])]].concat()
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

fn pale_strands() -> BrushRendering {
    BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() }
}

fn landing_tuft(touch: &str, face: &str, diameter: f32, degrees: f32, opening_width: f32, more: &[BrushMapping]) -> BrushSnapshot {
    let tip = BrushTip::Masks { assets: [touch, face].map(AssetId::from).into(), order: BrushTipOrder::Once };
    let ink = [
        added(within(pressure(BrushTarget::GrainFillGaps, 1.4, 0., 1.), 0.22, 0.4)),
        added(BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::GrainFillGaps, 0.2, 0.85, 1.) }),
    ];
    let mappings = [
        more, &landing_only(BrushTarget::GrainFillGaps, 0., &ink), &landing_only(BrushTarget::Rotation, 1., &[turned_per_stroke(9.)]),
        &[landing_steps(BrushTarget::Diameter, 1., [opening_width, 1.])],
    ].concat();
    BrushSnapshot { path: BrushPath { fade_steps: 15, ..Default::default() }, ..ink_tuft(tip, diameter, degrees, [0.06, 1.04], &mappings) }
}

pub(crate) fn stamp_brush(preset: DefaultBrushPreset) -> BrushSnapshot {
    use DefaultBrushPreset as P;
    use GrainBlendMode::{Height, LinearHeight, Subtract};
    match preset {
        P::Sketcher => in_own_frame(|| BrushSnapshot {
            tip: image(SPLIT_LEAD_NATURAL_TIP_ASSET),
            diameter: 22.,
            flow: 0.6,
            spacing: 0.05,
            angle_radians: 0.5,
            shape: BrushShape { rotation_jitter: 0.06, ..Default::default() },
            path: BrushPath { jitter_across: 0.02, ..Default::default() },
            grain: drawing_tooth(Height, 0.42, 0.35),
            mappings: Arc::from([flow(0.24, 1., 1.2), size(0.75, 1.15)]),
            ..Default::default()
        }),
        P::Chisel => in_own_frame(|| BrushSnapshot {
            tip: image(CHISEL_FELT_NATURAL_TIP_ASSET),
            diameter: 46.,
            aspect: 3.4,
            angle_radians: -0.7,
            flow: 1.,
            spacing: 0.02,
            rendering: marker_ink(),
            grain: tooth("bristol", LinearHeight, 0.3, 0.),
            mappings: Arc::from([size(0.85, 1.), flow(0.6, 1.1, 1.)]),
            ..Default::default()
        }),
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
            tip: image(INK_HAIRS_TIP_ASSET),
            diameter: 44.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            opacity: 0.95,
            spacing: 0.025,
            shape: along_stroke(0.),
            rendering: marker_ink(),
            grain: tooth("bristol", LinearHeight, 0.3, 0.),
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.06, 1., 1.2), flow(0.7, 1., 1.)]),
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
            tip: images(&[
                SMARDEN_CRUMB_01_TIP_ASSET,
                SMARDEN_CRUMB_02_TIP_ASSET,
                SMARDEN_CRUMB_03_TIP_ASSET,
                SMARDEN_CRUMB_04_TIP_ASSET,
            ]),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 0.82,
            spacing: 0.055,
            shape: BrushShape { follow_direction: 1., ..flipped(0.15, 0.) },
            grain: surface("rough", Subtract, 0.5, 0.48, 0., 0.38),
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
        P::PowderPastel => in_own_frame(|| BrushSnapshot {
            tip: image(POWDER_CAKE_TIP_ASSET),
            diameter: 64.,
            angle_radians: FRAC_PI_2,
            flow: 0.19,
            spacing: 0.05,
            shape: along_stroke(0.3),
            grain: tooth("cold_press", Height, 0.9, 0.45).map(|grain| BrushGrain { scale: 1.9, ..grain }),
            mappings: Arc::from([flow(0.17, 1., 1.9), size(0.85, 1.)]),
            ..Default::default()
        }),
        P::OilStick => in_own_frame(|| BrushSnapshot {
            tip: image(WAX_STICK_NATURAL_TIP_ASSET),
            diameter: 48.,
            flow: 0.24,
            spacing: 0.04,
            shape: along_stroke(0.),
            grain: tooth("cold_press", Height, 0.65, 0.4),
            mappings: Arc::from([flow(0.18, 1., 1.5), size(0.8, 1.1)]),
            wet_mix: paint_load(0.87, 0.),
            ..Default::default()
        }),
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
            shape: BrushShape { size_jitter: 0.045, rotation_jitter: 0.016, follow_direction: 1., follow_tilt: 0.24, follow_twist: 0.86, flip_x_probability: 0.5, tilt_gradation: 0.06, ..Default::default() },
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
            tip: image(PAINT_DROPS_TIP_ASSET),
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
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.57, output_bias: 0.38, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.55, output_scale: -0.05, output_bias: 1.05, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 12., output_scale: -0.78, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.05, output_bias: 0.075, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.52, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.42, output_bias: 0.63, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.0375, output_bias: 1.0375, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.11, output_bias: -0.055, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.86, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.024, rotation_jitter: 0.007, follow_direction: 1., follow_tilt: 0.2, follow_twist: 0.9, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(BRIGHTLING_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.22,
                contact_fill: 1.69,
                interior_streaks: 0.075,
                edge_softness: 0.09,
                texture_width: 1.3,
                spread_with_pressure: 0.14,
                repeat_length: 10.,
                contact_gain: 1.4,
                contact_contrast: 1.28,
                contact_rim_relief: 0.23,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.87, mix_space: ColorMixSpace::Paint, ..Default::default() },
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
        P::GouacheFlat => in_own_frame(|| BrushSnapshot {
            tip: images(&[GOUACHE_R3V2_01_TIP_ASSET, GOUACHE_R3V2_02_TIP_ASSET, GOUACHE_R3V2_03_TIP_ASSET, GOUACHE_R3V2_04_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.035,
            aspect: 1.03,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.35, output_bias: 0.65, curve: BrushCurve { samples: [0., 0.097400576, 0.17678577, 0.25054502, 0.32087296, 0.38875476, 0.45474884, 0.5192133, 0.5823967, 0.64448094, 0.7056048, 0.76587737, 0.8253865, 0.8842047, 0.94239205, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.4104, output_bias: 0.3096, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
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
            shape: BrushShape { size_jitter: 0.028, rotation_jitter: 0.008, follow_direction: 1., follow_tilt: 0.2, follow_twist: 0.9, tilt_gradation: 0.06, ..Default::default() },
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
        }),
        P::AcrylicRound => in_own_frame(|| BrushSnapshot {
            tip: images(&[ACRYLIC_ROUND_R3V1_01_TIP_ASSET, ACRYLIC_ROUND_R3V1_02_TIP_ASSET, ACRYLIC_ROUND_R3V1_03_TIP_ASSET, ACRYLIC_ROUND_R3V1_04_TIP_ASSET]),
            diameter: 80.,
            flow: 1.,
            spacing: 0.028,
            aspect: 0.86,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.84, output_bias: 0.16, curve: BrushCurve { samples: [0., 0.20790602, 0.31078815, 0.3931854, 0.46458146, 0.5287735, 0.58775294, 0.64272314, 0.6944792, 0.74358004, 0.7904366, 0.8353622, 0.878602, 0.9203525, 0.9607742, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.612, output_bias: 0.288, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.23, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.161, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 20., output_scale: -0.6, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 0.75, output_scale: -0.05, output_bias: 0.085, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.46, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 350., input_max: 1800., output_scale: -0.15, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.48, output_bias: 0.52, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.3, output_bias: 0.85, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.16, output_bias: 0.92, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: -0.12, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.09, ..Default::default() },
            shape: BrushShape { size_jitter: 0.026, rotation_jitter: 0.014, follow_direction: 0.95, follow_tilt: 0.18, flip_x_probability: 0.5, tilt_gradation: 0.13, ..Default::default() },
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
            wet_mix: BrushWetMix { pull: 0.65, mix_space: ColorMixSpace::Paint, ..Default::default() },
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
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.3948, output_bias: 0.5452, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.85, output_scale: -0.14, output_bias: 1.14, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 32., output_scale: -0.12, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.08, output_bias: 0.2, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.04, output_bias: 0.96, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.105, output_bias: 1.105, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.18, ..Default::default() },
            shape: BrushShape { size_jitter: 0.036, rotation_jitter: 0.012, follow_direction: 1., follow_tilt: 0.22, follow_twist: 0.88, flip_x_probability: 0.5, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(THICK_OIL_PAINT_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                contact_fill: 1.62,
                interior_streaks: 0.2,
                edge_softness: 0.115,
                texture_width: 1.8,
                spread_with_pressure: 0.12,
                repeat_length: 16.,
                contact_gain: 2.2,
                contact_rim_relief: 0.23,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { charge_depletion: 0.003, pull: 0.8, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::HogFlat => in_own_frame(|| BrushSnapshot {
            tip: images(&[OIL_PAINT_R3V1_01_TIP_ASSET, OIL_PAINT_R3V1_02_TIP_ASSET, OIL_PAINT_R3V1_03_TIP_ASSET, OIL_PAINT_R3V1_04_TIP_ASSET]),
            diameter: 110.,
            flow: 1.,
            spacing: 0.035,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.72, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.68, output_bias: 0.32, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.19, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.133, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.7, output_scale: -0.06, output_bias: 1.06, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 16., output_scale: -0.72, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: -0.085, output_bias: 0.14, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 250., input_max: 1800., output_scale: -0.48, output_bias: 1., curve: BrushCurve { samples: [0., 0.08740129, 0.16309658, 0.2349238, 0.30434898, 0.37204105, 0.43838328, 0.5036236, 0.5679353, 0.6314459, 0.69425315, 0.75643444, 0.8180522, 0.8791579, 0.93979496, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.5, output_bias: 0.68, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.38, output_scale: -0.045, output_bias: 1.045, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.08, ..Default::default() },
            shape: BrushShape { size_jitter: 0.035, rotation_jitter: 0.014, follow_direction: 1., follow_tilt: 0.27, follow_twist: 0.85, tilt_gradation: 0.13, ..Default::default() },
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
                repeat_length: 12.,
                contact_gain: 1.37,
                contact_contrast: 1.32,
                contact_rim_relief: 0.27,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.87, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::BristlePaintbrush => BrushSnapshot {
            diameter: 92.,
            color_dynamics: BrushColorDynamics::default(),
            second_tip: Some(BrushSecondTip { tip: images(&[LOADED_BRISTLES_TIP_ASSET]), mode: SecondTipMode::Color, strength: 0.8, ..Default::default() }),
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
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.432, output_bias: 0.468, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.23, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.161, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.28, output_bias: 0.86, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 26., output_scale: -0.63, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 0.75, output_scale: -0.02, output_bias: 0.035, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.52, output_bias: 0.48, curve: BrushCurve { samples: [0., 0.108543836, 0.19162394, 0.267205, 0.33829406, 0.4062193, 0.4717253, 0.5352856, 0.5972263, 0.6577851, 0.71714205, 0.7754382, 0.83278674, 0.8892804, 0.9449964, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.26, output_bias: 0.87, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: 0.9, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.2, output_bias: -0.1, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 0.88, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.18, output_bias: 0.91, curve: BrushCurve::LINEAR, rule: None },
            ]),
            path: BrushPath { spacing_jitter: 0.09, ..Default::default() },
            shape: BrushShape { size_jitter: 0.025, rotation_jitter: 0.012, follow_direction: 1., follow_tilt: 0.26, follow_twist: 0.84, tilt_gradation: 0.13, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(MUNGRISDALE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.16,
                contact_fill: 1.27,
                interior_streaks: 0.015,
                edge_softness: 0.18,
                texture_width: 1.65,
                spread_with_pressure: 0.12,
                repeat_length: 15.,
                contact_gain: 1.1,
                contact_contrast: 1.15,
                contact_rim_relief: 0.24,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.93, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::PaintingKnife => in_own_frame(|| BrushSnapshot {
            tip: images(&[PAINTING_KNIFE_R3V2_01_TIP_ASSET, PAINTING_KNIFE_R3V2_02_TIP_ASSET, PAINTING_KNIFE_R3V2_03_TIP_ASSET, PAINTING_KNIFE_R3V2_04_TIP_ASSET]),
            diameter: 100.,
            flow: 1.,
            spacing: 0.025,
            aspect: 0.82,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.42, output_bias: 0.58, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.3588, output_bias: 0.4212, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.24, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.168, output_bias: 1., curve: BrushCurve { samples: [0., 0.04441146, 0.0985552, 0.157103, 0.21870768, 0.28269008, 0.3486334, 0.41625342, 0.48534274, 0.5557429, 0.6273286, 0.6999977, 0.77366596, 0.8482618, 0.9237241, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.08, output_bias: 0.96, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.7, output_scale: -0.03, output_bias: 1.03, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 15., output_scale: -0.5, output_bias: 1., curve: BrushCurve { samples: [0., 0.025839066, 0.06586691, 0.11386506, 0.16790274, 0.22692707, 0.29025584, 0.35740378, 0.42800444, 0.5017694, 0.5784646, 0.6578955, 0.7398974, 0.82432854, 0.9110656, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainInteriorStreaks, combine: BrushCombine::Replace, input_min: 0., input_max: 1., output_scale: 0., output_bias: 0., curve: BrushCurve::LINEAR, rule: None },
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
            shape: BrushShape { size_jitter: 0.021, rotation_jitter: 0.006, follow_direction: 1., follow_tilt: 0.2, follow_twist: 0.95, tilt_gradation: 0.06, ..Default::default() },
            grain: Some(BrushGrain {
                texture: Some(AssetId::from(PAINTING_KNIFE_STROKE_TEXTURE)),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                brightness: -0.14, contact_fill: 2.03,
                edge_softness: 0.088,
                texture_width: 1.78,
                spread_with_pressure: 0.105,
                contact_gain: 1.18,
                contact_contrast: 1.05,
                contact_rim_relief: 0.2,
                ..Default::default()
            }),
            wet_mix: BrushWetMix { pull: 0.7, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::Sumi => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Masks { assets: [SUMI_01_TIP_ASSET, SUMI_02_TIP_ASSET, SUMI_03_TIP_ASSET, SUMI_04_TIP_ASSET, SUMI_05_TIP_ASSET, SUMI_06_TIP_ASSET, SUMI_07_TIP_ASSET, SUMI_08_TIP_ASSET, SUMI_09_TIP_ASSET, SUMI_10_TIP_ASSET, SUMI_11_TIP_ASSET, SUMI_12_TIP_ASSET, SUMI_13_TIP_ASSET, SUMI_14_TIP_ASSET, SUMI_15_TIP_ASSET, SUMI_16_TIP_ASSET].map(AssetId::from).into(), order: BrushTipOrder::Once },
            diameter: 168.,
            flow: 1.,
            spacing: 0.025,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 3.1111112, output_bias: -2.8864198, curve: BrushCurve { samples: [0.9047619, 1., 0.99206346, 0.98214287, 0.96746033, 0.96944445, 0.9722222, 0.97301584, 0.9722222, 0.9742063, 0.9785714, 0.3670635, 0.3996032, 0., 0.13055556, 0.29087302] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.81, output_bias: 0.19, curve: BrushCurve { samples: [0., 1., 1., 0.36419752, 0.41975307, 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 3.1111112, output_bias: -0.22469136, curve: BrushCurve { samples: [0.0952381, 0., 0.007936508, 0.017857144, 0.032539684, 0.030555556, 0.027777778, 0.026984127, 0.027777778, 0.025793651, 0.021428572, 0.63293654, 0.6003968, 1., 0.86944443, 0.709127] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 16000., output_scale: 0.2, output_bias: 0.8, curve: BrushCurve { samples: [1., 0.93333334, 0.72512627, 0.61702913, 0.53333336, 0.46251616, 0.4, 0.34340948, 0.2913236, 0.24281222, 0.19722703, 0.15409483, 0.11305769, 0.073837064, 0.03621118, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.06, output_bias: 0.97, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.857, output_bias: 0.473, curve: BrushCurve { samples: [0.20301561, 1., 0.88152933, 0.21696861, 0.12022, 0.122877546, 0.13368483, 0.12572181, 0.1070432, 0.09020067, 0.10473334, 0.11887237, 0.12642406, 0.13908532, 0.22024772, 0.33548734] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 42., output_scale: 0.972, output_bias: 0.178, curve: BrushCurve { samples: [1., 0.88374484, 0.76748973, 0.46502057, 0.4722222, 0.49279836, 0.24464197, 0.053497944, 0.014403292, 0., 0.010288066, 0.014403292, 0.014403292, 0.014403292, 0.014403292, 0.014403292] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.02, output_scale: 1., output_bias: 0., curve: BrushCurve { samples: [0., 0.068820514, 0.13764103, 0.20646153, 0.27528206, 0.34410256, 0.41292307, 0.4817436, 0.5505641, 0.61975, 0.69125, 0.76275, 0.83425, 0.90575, 0.97725, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 16000., output_scale: 0.15, output_bias: 0.85, curve: BrushCurve { samples: [1., 0.96121264, 0.78769517, 0.68391865, 0.59931034, 0.5252789, 0.45827174, 0.396394, 0.33848825, 0.28378353, 0.23173457, 0.18193838, 0.13408662, 0.08793692, 0.043294523, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeRandom, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.048, output_bias: 0.976, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.115, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 51., output_scale: 0.14720343, output_bias: 0.93279654, curve: BrushCurve { samples: [0.45653442, 0.45653442, 0.45653442, 0.6304434, 0.8152217, 1., 0.43739194, 0., 0.0066051413, 0.034976, 0.04665812, 0.04665812, 0.04665812, 0.04665812, 0.04665812, 0.04665812] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.948, output_bias: 0.052, curve: BrushCurve { samples: [0., 0.048170127, 0.10469631, 0.16487454, 0.22755426, 0.2921623, 0.35834983, 0.42588034, 0.4945823, 0.56432515, 0.63500595, 0.70654136, 0.7788625, 0.85191125, 0.925638, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.15, output_bias: 1., curve: BrushCurve { samples: [1., 0.74, 0.55, 0.63, 0.71, 0.79, 0.87, 0.87, 0.54, 0.24, 0.03, 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 2., output_scale: 0.38183567, output_bias: 0.75, curve: BrushCurve { samples: [0., 0.1864419, 0.45781434, 0.7509936, 0.95174503, 1., 0.9769877, 0.94369155, 0.89143896, 0.8327552, 0.7827174, 0.74312985, 0.7036676, 0.67186254, 0.65549827, 0.6547319] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Spacing, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.13386364, output_bias: 0., curve: BrushCurve { samples: [0.9354839, 1., 0.9516129, 0.83870965, 0.83870965, 0.6579974, 0.50092655, 0.38524508, 0.2967377, 0.22697899, 0.17067276, 0.12432999, 0.08556245, 0.0526825, 0.024465036, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1.7, output_scale: 0.7, output_bias: 1., curve: BrushCurve { samples: [0., 0., 0., 1., 1., 1., 1., 1., 0.9611896, 0.84995335, 0.6900879, 0.50555545, 0.32031825, 0.15833846, 0.043578316, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.24, output_bias: 1., curve: BrushCurve { samples: [0.7258065, 0.09677419, 0.09677419, 1., 1., 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.09677419, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainEdgeSoftness, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.902439, output_bias: 0.09756097, curve: BrushCurve { samples: [0., 1., 1., 0., 0., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Spacing, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.8025, output_bias: 1., curve: BrushCurve { samples: [0.3158946, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 0.7628294, 1., 1., 1., 1., 0.7167129, 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Spacing, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.13386364, output_bias: -0.13386364, curve: BrushCurve { samples: [0.06451613, 0., 0.048387095, 0.16129032, 0.16129032, 0.34200257, 0.49907345, 0.6147549, 0.7032623, 0.773021, 0.8293272, 0.87567, 0.91443753, 0.9473175, 0.975535, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.618, output_bias: 0.382, curve: BrushCurve { samples: [1., 1., 0.9692557, 0.7491909, 0.26375404, 0., 0.097087376, 0.15210356, 0.26375404, 0.40453073, 0.50970876, 0.72977346, 0.8446602, 0.9288026, 0.98058254, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Aspect, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.75, output_scale: 1.408, output_bias: 0.922, curve: BrushCurve { samples: [0.055397727, 1., 0.765625, 0.43892047, 0.20454545, 0.07741477, 0.019886363, 0., 0.012073863, 0.048295453, 0.09090909, 0.140625, 0.1796875, 0.16477273, 0.10369318, 0.055397727] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Spacing, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1.15, output_bias: 0.1, curve: BrushCurve { samples: [0.782609, 0.782609, 0.347826, 0., 0., 0.782609, 1., 1., 1., 1., 1., 1., 1., 1., 0.782609, 0.782609] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::GrainTextureWidth, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 5.7, output_bias: 1., curve: BrushCurve { samples: [0.13333334, 0., 0., 0.9649123, 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::ScatterAcross, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.099, output_bias: 0., curve: BrushCurve { samples: [0., 0., 0., 1., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Rotation, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 255.9961, output_bias: 0.00390625, curve: BrushCurve { samples: [0.0011866824, 1., 1., 0., 0., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Random, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 1., output_scale: 0.024543693, output_bias: 0.030805077, curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::FadeSteps, target: BrushTarget::Rotation, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 255.9961, output_bias: 0.00390625, curve: BrushCurve { samples: [0.012680247, 0., 0., 1., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.] }, rule: None },
            ]),
            path: BrushPath { jitter_across: 0.003, fade_steps: 15, ..Default::default() },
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
        P::WetSumi => in_own_frame(|| BrushSnapshot {
            shape: BrushShape { size_jitter: 0.009, ..Default::default() },
            rendering: pale_strands(),
            grain: Some(BrushGrain {
                edge_softness: 0.853, texture_width: 1.08, contact_contrast: 0.54, contact_rim_relief: 0.62, contact_rim_fade: 0.39, paper_tooth: 0.032,
                ..ink_stroke(WET_SUMI_STROKE_TEXTURE, 1.366, 36.)
            }),
            ..ink_tuft(image(WET_SUMI_TIP_ASSET), 104., 42., [0.123, 1.055], &[soft_tail(), turned_per_stroke(5.)])
        }),
        P::SplitEdgeSumi => in_own_frame(|| BrushSnapshot {
            shape: BrushShape { size_jitter: 0.013, ..Default::default() },
            rendering: pale_strands(),
            grain: Some(BrushGrain {
                edge_softness: 0.892, texture_width: 1.145, contact_contrast: 0.846, contact_rim_relief: 0.62, contact_rim_fade: 0.39, paper_tooth: 0.13,
                start_at_stroke_start: true,
                ..ink_stroke(SPLIT_EDGE_SUMI_STROKE_TEXTURE, 1.314, 36.)
            }),
            ..ink_tuft(image(SPLIT_EDGE_SUMI_TIP_ASSET), 105., 22., [0.138, 1.095], &[
                within(pressure(BrushTarget::Opacity, 0.79, 1., 1.), 0.05, 0.42), soft_tail(), turned_per_stroke(6.),
            ])
        }),
        P::GrainySumi => in_own_frame(|| BrushSnapshot {
            spacing: 0.018,
            path: BrushPath { jitter_across: 0.005, ..Default::default() },
            shape: BrushShape { size_jitter: 0.033, ..Default::default() },
            rendering: pale_strands(),
            grain: Some(BrushGrain {
                edge_softness: 1., texture_width: 1.08, contact_contrast: 0.65, contact_rim_relief: 0.466, contact_rim_fade: 0.39, paper_tooth: 0.169,
                ..ink_stroke(GRAINY_SUMI_STROKE_TEXTURE, 1.488, 36.)
            }),
            ..ink_tuft(image(GRAINY_SUMI_TIP_ASSET), 92., 20., [0.145, 1.13], &[soft_tail(), turned_per_stroke(6.)])
        }),
        P::SplinterSumi => in_own_frame(|| BrushSnapshot {
            grain: Some(BrushGrain { contact_rim_relief: 0.7, contact_rim_fade: 0.1, paper_tooth: 0.1, ..ink_stroke(SUMI_STROKE_TEXTURE, 1.1, 30.) }),
            ..landing_tuft(SPLINTER_SUMI_TOUCH_TIP_ASSET, SPLINTER_SUMI_TIP_ASSET, 98., 20., 0.86, &[
                within(pressure(BrushTarget::GrainFillGaps, 2., 1., 1.), 0.2, 0.45),
            ])
        }),
        P::SplayedSumi => in_own_frame(|| BrushSnapshot {
            spacing: 0.018,
            grain: Some(BrushGrain {
                contact_gain: 1., contact_contrast: 0.91, contact_rim_relief: 0.951, contact_rim_fade: 0.1, paper_tooth: 0.37,
                ..ink_stroke(SPLAYED_SUMI_STROKE_TEXTURE, 1.065, 22.)
            }),
            ..ink_tuft(image(SPLAYED_SUMI_TIP_ASSET), 100., 88., [0.123, 1.025], &[
                turned_per_stroke(4.),
                BrushMapping { sensor: BrushSensor::StrokeRandom, ..pressure(BrushTarget::GrainTextureWidth, 0.65, 1.35, 1.) },
            ])
        }),
        P::FadingWash => in_own_frame(|| BrushSnapshot {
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
        }),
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
            grain: Some(BrushGrain { contact_rim_relief: 0.7, contact_rim_fade: 0.1, paper_tooth: 0.3, ..ink_stroke(BANDED_INK_STROKE_TEXTURE, 0.7, 20.) }),
            ..landing_tuft(BANDED_INK_TOUCH_TIP_ASSET, BANDED_INK_TIP_ASSET, 96., 70., 0.94, &[])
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
        P::SoftLayeredGouache => in_own_frame(|| BrushSnapshot {
            tip: images(&[SOFT_LAYERED_GOUACHE_R3V2_01_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_02_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_03_TIP_ASSET, SOFT_LAYERED_GOUACHE_R3V2_04_TIP_ASSET]),
            diameter: 90.,
            flow: 1.,
            spacing: 0.032,
            angle_radians: FRAC_PI_2,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.45, output_bias: 0.55, curve: BrushCurve { samples: [0., 0.114584796, 0.19950372, 0.27594593, 0.34735614, 0.41524366, 0.48044977, 0.54350734, 0.60478216, 0.6645398, 0.72298115, 0.78026325, 0.8365117, 0.8918292, 0.9463013, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.37, output_bias: 0.63, curve: BrushCurve { samples: [0., 0.10007427, 0.18038397, 0.25461003, 0.32514226, 0.3930492, 0.4589348, 0.52318555, 0.5860692, 0.64778155, 0.7084716, 0.7682564, 0.8272304, 0.88547087, 0.9430425, 1.] }, rule: None },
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
            shape: BrushShape { size_jitter: 0.027, rotation_jitter: 0.011, follow_direction: 1., follow_tilt: 0.24, follow_twist: 0.86, tilt_gradation: 0.13, ..Default::default() },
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
            wet_mix: BrushWetMix { pull: 0.65, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::DoubleLoadedAcrylicFlat => in_own_frame(|| BrushSnapshot {
            tip: images(&[DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_01_TIP_ASSET, DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_02_TIP_ASSET, DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_03_TIP_ASSET, DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_04_TIP_ASSET]),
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
            shape: BrushShape { size_jitter: 0.022, rotation_jitter: 0.008, follow_direction: 1., follow_tilt: 0.23, follow_twist: 0.9, tilt_gradation: 0.06, ..Default::default() },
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
            second_tip: Some(BrushSecondTip { tip: images(&[DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_COLOR_01_TIP_ASSET]), mode: SecondTipMode::Color, ..Default::default() }),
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
        P::AcrylicFan => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                ACRYLIC_FAN_NATURAL_01_TIP_ASSET, ACRYLIC_FAN_NATURAL_02_TIP_ASSET,
                FAN_PHYSICAL_R2_01_TIP_ASSET, FAN_PHYSICAL_R2_02_TIP_ASSET,
            ]),
            diameter: 110.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.052,
            shape: BrushShape { flip_x_probability: 0.14, ..tufts(0.009, 0.031) },
            path: BrushPath { jitter_along: 0.038, jitter_across: 0.006, spacing_jitter: 0.65, ..Default::default() },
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
            mappings: Arc::from([size(0.43, 1.), flow(0.055, 1., 1.12)]),
            wet_mix: BrushWetMix { mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::BristleDab => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_01_TIP_ASSET, OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_02_TIP_ASSET,
                OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_03_TIP_ASSET, OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_04_TIP_ASSET,
            ]),
            second_tip: Some(BrushSecondTip::default()),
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
            second_tip: Some(BrushSecondTip::default()),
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
            second_tip: Some(BrushSecondTip::default()),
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
                SEA_SPONGE_NATURAL_01_TIP_ASSET, SEA_SPONGE_NATURAL_02_TIP_ASSET, SEA_SPONGE_NATURAL_03_TIP_ASSET,
                SEA_SPONGE_NATURAL_04_TIP_ASSET, SEA_SPONGE_NATURAL_05_TIP_ASSET, SEA_SPONGE_NATURAL_06_TIP_ASSET,
                SEA_SPONGE_NATURAL_07_TIP_ASSET, SEA_SPONGE_NATURAL_08_TIP_ASSET,
            ]),
            diameter: 110.,
            aspect: 0.92,
            hardness: 1.,
            flow: 0.68,
            opacity: 0.94,
            spacing: 0.26,
            grain: spray_dust(),
            shape: flipped(1., 0.34),
            path: scattered(0.16, 0.24),
            mappings: Arc::from([size(0.62, 1.06), flow(0.36, 1., 1.12)]),
            ..Default::default()
        }),
        P::ToothbrushSpray => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                TOOTHBRUSH_NATURAL_01_TIP_ASSET, TOOTHBRUSH_NATURAL_02_TIP_ASSET, TOOTHBRUSH_NATURAL_03_TIP_ASSET,
                TOOTHBRUSH_NATURAL_04_TIP_ASSET, TOOTHBRUSH_NATURAL_05_TIP_ASSET, TOOTHBRUSH_NATURAL_06_TIP_ASSET,
                TOOTHBRUSH_NATURAL_07_TIP_ASSET, TOOTHBRUSH_NATURAL_08_TIP_ASSET,
            ]),
            diameter: 135.,
            hardness: 1.,
            flow: 0.86,
            opacity: 0.96,
            spacing: 0.24,
            grain: spray_dust(),
            shape: flipped(1., 0.38),
            path: scattered(0.24, 0.28),
            mappings: Arc::from([size(0.64, 1.06), flow(0.57, 1., 0.92), pressure(BrushTarget::Spacing, 1.8, 0.7, 0.85)]),
            ..Default::default()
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
        P::PaintMarkerChisel => in_own_frame(|| BrushSnapshot {
            tip: image(CHISEL_FELT_TIP_ASSET),
            diameter: 56.,
            aspect: 3.,
            angle_radians: 1.57,
            hardness: 0.99,
            flow: 1.,
            spacing: 0.025,
            shape: BrushShape { follow_tilt: 1., ..Default::default() },
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.62, 1., 0.7), flow(0.85, 1., 1.), tilt(BrushTarget::Aspect, 1., 0.78)]),
            ..Default::default()
        }),
        P::CharcoalDust => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                C5_NATURAL_GRAIN_01_TIP_ASSET, C5_NATURAL_GRAIN_02_TIP_ASSET, C5_NATURAL_GRAIN_03_TIP_ASSET,
                C5_NATURAL_GRAIN_04_TIP_ASSET, C5_NATURAL_GRAIN_05_TIP_ASSET,
            ]),
            diameter: 8.5,
            hardness: 0.95,
            flow: 0.97,
            spacing: 2.,
            grain: surface("ingres", GrainBlendMode::Multiply, 0.18, 0., 0., 1.),
            shape: BrushShape { count: 6, count_jitter: 0.45, rotation_jitter: 1., size_jitter: 0.6, ..Default::default() },
            path: BrushPath {
                continuous_rate_hz: 12.,
                jitter_across: 4.5,
                jitter_along: 3.51,
                particle_bias: 0.35,
                scatter_radial: true,
                spacing_jitter: 0.6,
                ..Default::default()
            },
            mappings: Arc::from([
                pressure(BrushTarget::Diameter, 0.5, 1., 0.7),
                pressure(BrushTarget::Count, 0.27, 1., 1.05),
                flow(0.45, 1., 1.),
                tilt(BrushTarget::Aspect, 1., 1.45),
                speed(BrushTarget::Flow, 1., 0.58, [110., 600.]),
            ]),
            ..Default::default()
        }),
        P::PastelStipple => in_own_frame(|| {
            let dust = stamp_brush(P::CharcoalDust);
            BrushSnapshot {
                tip: images(&[
                    PA5_NATURAL_GRAIN_01_TIP_ASSET, PA5_NATURAL_GRAIN_02_TIP_ASSET, PA5_NATURAL_GRAIN_03_TIP_ASSET,
                    PA5_NATURAL_GRAIN_04_TIP_ASSET, PA5_NATURAL_GRAIN_05_TIP_ASSET, PA5_NATURAL_GRAIN_06_TIP_ASSET,
                    PA5_NATURAL_GRAIN_07_TIP_ASSET,
                ]),
                diameter: 13.,
                flow: 0.98,
                spacing: 1.8,
                grain: surface("pastel_paper", GrainBlendMode::Multiply, 0.1, 0., 0., 1.),
                shape: BrushShape { count: 5, ..dust.shape },
                path: BrushPath { continuous_rate_hz: 9., jitter_across: 2.2, jitter_along: 1.72, ..dust.path },
                ..dust
            }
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
        P::PaperTowel => in_own_frame(|| BrushSnapshot {
            tip: image(PAPER_TOWEL_TIP_ASSET),
            diameter: 180.,
            spacing: 0.033,
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::GrainFillGaps, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.5, output_bias: 0.5, curve: BrushCurve { samples: [0., 0.186667, 0.373333, 0.56, 0.64, 0.72, 0.8, 0.866667, 0.933333, 1., 1., 1., 1., 1., 1., 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.67, output_scale: 0.4, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Opacity, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 0.44, output_bias: 0., curve: BrushCurve { samples: [0., 0.025, 0.05, 0.075, 0.094697, 0.114394, 0.134091, 0.153788, 0.173485, 0.193182, 0.225, 0.256818, 0.288636, 0.525758, 0.762879, 1.] }, rule: None },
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
        }),
        _ => unreachable!("not an image-tip brush"),
    }
}
