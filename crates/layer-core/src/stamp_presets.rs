//! Built-in media drawn with image tips.
use crate::tip_masks::*;
use crate::*;
use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

fn pressure(target: BrushTarget, light: f32, heavy: f32, power: f32) -> BrushMapping {
    BrushMapping {
        target,
        output_bias: light,
        output_scale: heavy - light,
        curve: BrushCurve { samples: BrushCurve::LINEAR.samples.map(|input| input.powf(power)) },
        ..BrushMapping::pressure_size()
    }
}

fn flow(light: f32, heavy: f32, power: f32) -> BrushMapping {
    pressure(BrushTarget::Flow, light, heavy, power)
}

fn size(light: f32, heavy: f32) -> BrushMapping {
    pressure(BrushTarget::Diameter, light, heavy, 1.)
}

fn image(asset: &str) -> BrushTip {
    BrushTip::Mask(AssetId::from(asset))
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
    BrushShape { follow_direction: 1., initial_direction: true, rotation_jitter, ..Default::default() }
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
        P::Sketcher => BrushSnapshot {
            tip: image(SPLIT_LEAD_TIP_ASSET),
            diameter: 22.,
            flow: 0.6,
            spacing: 0.05,
            angle_radians: 0.5,
            shape: BrushShape { rotation_jitter: 0.06, ..Default::default() },
            path: BrushPath { jitter_across: 0.02, ..Default::default() },
            grain: drawing_tooth(Height, 0.42, 0.35),
            mappings: Arc::from([flow(0.24, 1., 1.2), size(0.75, 1.15)]),
            ..Default::default()
        },
        P::Chisel => BrushSnapshot {
            tip: image(CHISEL_FELT_TIP_ASSET),
            diameter: 46.,
            aspect: 3.4,
            angle_radians: -0.7,
            flow: 1.,
            spacing: 0.02,
            rendering: marker_ink(),
            grain: tooth("bristol", LinearHeight, 0.3, 0.),
            mappings: Arc::from([size(0.85, 1.), flow(0.6, 1.1, 1.)]),
            ..Default::default()
        },
        P::BulletTip => BrushSnapshot {
            tip: image(BULLET_FELT_TIP_ASSET),
            diameter: 30.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.03,
            shape: along_stroke(0.),
            rendering: marker_ink(),
            mappings: Arc::from([
                size(0.88, 1.06),
                flow(0.96, 1., 1.),
                BrushMapping {
                    sensor: BrushSensor::Speed,
                    input_max: 900.,
                    ..flow(1.14, 0.9, 1.)
                },
            ]),
            ..Default::default()
        },
        P::BrushNib => BrushSnapshot {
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
        },
        P::PaintMarker => BrushSnapshot {
            tip: image(PAINT_FELT_TIP_ASSET),
            diameter: 28.,
            angle_radians: FRAC_PI_2,
            flow: 1.,
            spacing: 0.03,
            shape: along_stroke(0.),
            rendering: BrushRendering { accumulation: BrushAccumulation::Max, ..Default::default() },
            grain: drawing_tooth(Height, 0.3, 0.4),
            mappings: Arc::from([size(0.85, 1.2), flow(0.65, 1.25, 1.)]),
            ..Default::default()
        },
        P::Smoky => BrushSnapshot {
            tip: image(SOOT_TIP_ASSET),
            diameter: 90.,
            angle_radians: FRAC_PI_2,
            flow: 0.7,
            spacing: 0.04,
            shape: along_stroke(0.04),
            grain: tooth("rough", Subtract, 0.5, 0.35).map(|grain| BrushGrain { scale: 0.45, ..grain }),
            mappings: Arc::from([flow(0.14, 1., 1.4), size(0.8, 1.1)]),
            ..Default::default()
        },
        P::PowderPastel => BrushSnapshot {
            tip: image(POWDER_CAKE_TIP_ASSET),
            diameter: 64.,
            angle_radians: FRAC_PI_2,
            flow: 0.19,
            spacing: 0.05,
            shape: along_stroke(0.3),
            grain: tooth("cold_press", Height, 0.9, 0.45).map(|grain| BrushGrain { scale: 1.9, ..grain }),
            mappings: Arc::from([flow(0.17, 1., 1.9), size(0.85, 1.)]),
            ..Default::default()
        },
        P::OilStick => BrushSnapshot {
            tip: image(WAX_STICK_TIP_ASSET),
            diameter: 48.,
            flow: 0.24,
            spacing: 0.04,
            shape: along_stroke(0.),
            grain: tooth("cold_press", Height, 0.65, 0.4),
            mappings: Arc::from([flow(0.18, 1., 1.5), size(0.8, 1.1)]),
            wet_mix: paint_load(0.06, 0.),
            ..Default::default()
        },
        P::Scumble => BrushSnapshot {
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
        },
        P::SprayCan => BrushSnapshot {
            tip: image(SPRAY_MIST_TIP_ASSET),
            diameter: 90.,
            spacing: 0.2,
            shape: tumbling(),
            mappings: Arc::from([
                flow(0.5, 1., 1.),
                pressure(BrushTarget::Spacing, 2., 0.6, 0.6),
                size(0.8, 1.15),
            ]),
            ..Default::default()
        },
        P::Spatter => BrushSnapshot {
            tip: image(PAINT_DROPS_TIP_ASSET),
            diameter: 110.,
            flow: 1.,
            spacing: 0.2,
            shape: BrushShape { size_jitter: 0.5, ..tumbling() },
            path: BrushPath { jitter_along: 0.5, jitter_across: 0.3, ..Default::default() },
            mappings: Arc::from([size(0.8, 1.1), pressure(BrushTarget::Spacing, 2.6, 0.7, 0.7)]),
            ..Default::default()
        },
        P::Bright => BrushSnapshot {
            aspect: 1.6,
            flow: 0.95,
            ..bristles(BRIGHT_BRISTLES_TIP_ASSET, 80., paint_load(0.35, 0.015))
        },
        P::TexturedSmear => BrushSnapshot {
            flow: 0.4,
            grain: tooth("rough", Subtract, 0.6, 0.4).map(|grain| BrushGrain { scale: 0.5, ..grain }),
            mappings: Arc::from([flow(0.2, 1., 1.)]),
            ..bristles(CLOTH_PAD_TIP_ASSET, 110., smear(0.1))
        },
        P::CanvasSmear => BrushSnapshot {
            diameter: 110.,
            hardness: 0.9,
            flow: 0.25,
            spacing: 0.05,
            grain: tooth("canvas", Subtract, 1., 0.5).map(|grain| BrushGrain { placement: GrainPlacement::CanvasFixed, ..grain }),
            mappings: Arc::from([flow(0.2, 1., 1.)]),
            wet_mix: smear(0.3),
            ..Default::default()
        },
        P::StreakySmear => BrushSnapshot {
            aspect: 1.8,
            flow: 0.38,
            mappings: Arc::from([flow(0.2, 1., 1.)]),
            ..bristles(SMEAR_COMB_TIP_ASSET, 110., smear(0.1))
        },
        P::GouacheFlat => BrushSnapshot {
            flow: 0.2,
            grain: tooth("cold_press", Height, 0.25, 0.2),
            ..bristles(GOUACHE_FLAT_TIP_ASSET, 90., paint_load(0.1, 0.02))
        },
        P::AcrylicRound => bristles(ROUND_BRISTLES_TIP_ASSET, 80., paint_load(0.35, 0.015)),
        P::Scrub => BrushSnapshot {
            flow: 0.2,
            spacing: 0.05,
            shape: along_stroke(0.3),
            grain: tooth("cold_press", Height, 0.45, 0.2),
            ..bristles(SCUMBLE_RAG_TIP_ASSET, 100., paint_load(0.04, 0.008))
        },
        P::Spotter => BrushSnapshot {
            flow: 0.6,
            spacing: 0.04,
            mappings: Arc::from([flow(0.5, 1., 1.), size(0.4, 1.1)]),
            ..bristles(SMALL_DAB_TIP_ASSET, 24., paint_load(0.15, 0.002))
        },
        P::AllaPrima => BrushSnapshot {
            flow: 0.8,
            mappings: Arc::from([flow(0.12, 1., 1.4), size(0.8, 1.05)]),
            ..bristles(LOADED_BRISTLES_TIP_ASSET, 100., paint_load(0.7, 0.003))
        },
        P::HogFlat => BrushSnapshot { flow: 1., ..bristles(HOG_BRISTLES_TIP_ASSET, 110., paint_load(0.3, 0.015)) },
        P::Mongoose => BrushSnapshot { flow: 0.8, ..bristles(SOFT_FLAT_TIP_ASSET, 90., paint_load(0.6, 0.015)) },
        P::PaintingKnife => BrushSnapshot {
            flow: 0.4,
            grain: tooth("cold_press", Height, 0.2, 0.),
            ..bristles(KNIFE_EDGE_TIP_ASSET, 100., paint_load(0.4, 0.015))
        },
        _ => unreachable!("not an image-tip brush"),
    }
}
