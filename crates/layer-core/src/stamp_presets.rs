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
    BrushWetMix { attack, blur, wetness: 0.12, ..paint_load(pull, charge_depletion) }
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

fn smear(pull: f32) -> BrushWetMix {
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
            tip: image(DRY_BRISTLES_TIP_ASSET),
            diameter: 96.,
            aspect: 1.2,
            angle_radians: FRAC_PI_2,
            flow: 0.5,
            spacing: 0.035,
            shape: along_stroke(0.06),
            grain: tooth("cold_press", Height, 0.4, 0.6),
            mappings: Arc::from([flow(0.25, 1., 1.3), size(0.8, 1.)]),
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
            aspect: 1.6,
            flow: 0.95,
            ..bristles(BRIGHT_BRISTLES_TIP_ASSET, 80., paint_load(0.87, 0.015))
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
        P::GouacheFlat => in_own_frame(|| BrushSnapshot {
            flow: 0.2,
            grain: tooth("cold_press", Height, 0.25, 0.2),
            ..bristles(GOUACHE_FLAT_NATURAL_TIP_ASSET, 90., paint_load(0.1, 0.02))
        }),
        P::AcrylicRound => bristles(ROUND_BRISTLES_TIP_ASSET, 80., paint_load(0.65, 0.015)),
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
            flow: 0.6,
            spacing: 0.04,
            mappings: Arc::from([flow(0.5, 1., 1.), size(0.4, 1.1)]),
            ..bristles(SMALL_DAB_NATURAL_TIP_ASSET, 24., paint_load(0.15, 0.002))
        }),
        P::AllaPrima => in_own_frame(|| BrushSnapshot {
            flow: 0.86,
            shape: tufts(0.003, 0.015),
            path: BrushPath { spacing_jitter: 0.18, ..Default::default() },
            mappings: Arc::from([flow(0.12, 1., 1.4), size(0.8, 1.05)]),
            ..bristles(LOADED_BRISTLES_NATURAL_TIP_ASSET, 100., paint_load(0.8, 0.003))
        }),
        P::HogFlat => in_own_frame(|| BrushSnapshot { flow: 1., ..bristles(HOG_BRISTLES_TIP_ASSET, 110., paint_load(0.87, 0.015)) }),
        P::Mongoose => in_own_frame(|| BrushSnapshot { flow: 0.8, ..bristles(SOFT_FLAT_NATURAL_TIP_ASSET, 90., paint_load(0.93, 0.015)) }),
        P::PaintingKnife => in_own_frame(|| BrushSnapshot {
            flow: 0.4,
            grain: tooth("cold_press", Height, 0.2, 0.),
            ..bristles(KNIFE_EDGE_TIP_ASSET, 100., paint_load(0.7, 0.015))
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
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, edge_width: 1.45, ..Default::default() },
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
                burnt_edge: 0.95,
                edge_after_stroke: true,
                edge_width: 4.4,
                wet_edge: 0.95,
                ..Default::default()
            },
            mappings: Arc::from([size(0.69, 1.), flow(0.59, 1., 0.7), pressure(BrushTarget::GrainDepth, 1., 0.72, 1.)]),
            wet_mix: BrushWetMix { dilution: 0.56, pull: 0.25, wetness: 0.28, charge_depletion: 0.012, mix_space: ColorMixSpace::Paint, ..Default::default() },
            ..Default::default()
        }),
        P::CoffeeGouacheWash => in_own_frame(|| {
            let tea = stamp_brush(P::TeaGouacheWash);
            BrushSnapshot {
                flow: 0.86,
                opacity: 0.81,
                spacing: 0.082,
                grain: surface("rough", Subtract, 0.56, 0.57, 0.045, 1.1),
                rendering: BrushRendering { burnt_edge: 0.72, edge_width: 3.4, wet_edge: 0.66, ..tea.rendering },
                wet_mix: BrushWetMix { dilution: 0.3, charge_depletion: 0.021, ..tea.wet_mix },
                ..tea
            }
        }),
        P::SoftLayeredGouache => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                GOUACHE_SOFT_ORGANIC_01_TIP_ASSET, GOUACHE_SOFT_ORGANIC_02_TIP_ASSET,
                GOUACHE_SOFT_ORGANIC_03_TIP_ASSET, GOUACHE_SOFT_ORGANIC_04_TIP_ASSET,
            ]),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.028,
            shape: tufts(0.003, 0.004),
            grain: tooth("cold_press", GrainBlendMode::Multiply, 0.002, 0.08)
                .map(|grain| BrushGrain { brightness: 0.27, scale: 1.15, ..grain }),
            rendering: BrushRendering { alpha_threshold: 0.72, ..Default::default() },
            mappings: Arc::from([size(0.54, 1.), flow(0.78, 1., 0.8)]),
            wet_mix: paint_load(0.65, 0.001),
            ..Default::default()
        }),
        P::DoubleLoadedAcrylicFlat => in_own_frame(|| BrushSnapshot {
            tip: images(&[
                ACRYLIC_R2_PRESSED_FLAT_01_TIP_ASSET, ACRYLIC_R2_PRESSED_FLAT_02_TIP_ASSET,
                ACRYLIC_R2_PRESSED_FLAT_03_TIP_ASSET, ACRYLIC_R2_PRESSED_FLAT_04_TIP_ASSET,
            ]),
            second_tip: Some(BrushSecondTip {
                tip: images(&[ACRYLIC_R2_TWO_COLOR_SOFT_THREADS_01_TIP_ASSET]),
                mode: SecondTipMode::Color,
                spacing: 0.026,
                follow: 0.95,
                ..Default::default()
            }),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.028,
            shape: tufts(0.004, 0.013),
            color_dynamics: BrushColorDynamics { secondary_color_rgba_linear: [1., 0.51, 0.025, 1.], ..Default::default() },
            grain: surface("canvas", GrainBlendMode::Compare, 0.08, 0., 0.12, 0.88),
            rendering: BrushRendering { alpha_threshold: 0.36, ..Default::default() },
            mappings: Arc::from([size(0.54, 1.), flow(0.71, 1., 0.8)]),
            wet_mix: paint_load(0.12, 0.006),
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
            grain: surface("rough", GrainBlendMode::Compare, 0.3, 0.65, 0.21, 0.42),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.52, ..Default::default() },
            mappings: Arc::from([size(0.37, 1.), flow(0.98, 1., 1.), added(pressure(BrushTarget::GrainDepth, 0.1, 0.02, 1.))]),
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
            flow: 0.98,
            spacing: 0.037,
            shape: BrushShape { flip_x_probability: 0.14, ..tufts(0.009, 0.031) },
            path: BrushPath { jitter_along: 0.038, jitter_across: 0.006, spacing_jitter: 0.65, ..Default::default() },
            grain: surface("canvas", GrainBlendMode::Compare, 0.27, 0.2, 0.1, 0.81),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.2, ..Default::default() },
            mappings: Arc::from([size(0.43, 1.), flow(0.055, 1., 1.12), added(pressure(BrushTarget::GrainDepth, 0.32, 0.07, 1.))]),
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
            grain: surface("rough", GrainBlendMode::Compare, 0.035, 0.53, 0.18, 0.39),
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
            spacing: 0.055,
            shape: tufts(0.005, 0.012),
            path: BrushPath { spacing_offset_px: 0.56, ..Default::default() },
            grain: surface("rough", GrainBlendMode::Multiply, 0., 0.53, 0.18, 0.37),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, alpha_threshold: 0.18, ..Default::default() },
            taper: BrushTaper { fixed_widths: [0., 1.2], pointiness: 0.72, ..Default::default() },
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
            rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, alpha_threshold: 0.17, ..Default::default() },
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
        _ => unreachable!("not an image-tip brush"),
    }
}
