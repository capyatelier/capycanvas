//! Built-in media using the shared GPU contact model.
use crate::stamp_presets::{flow, pressure, size, speed};
use crate::*;
use std::sync::Arc;

pub const CONTACT_BRUSH_PRESETS: [DefaultBrushPreset; 43] = [
    DefaultBrushPreset::Pencil,
    DefaultBrushPreset::GrainPencil,
    DefaultBrushPreset::Woodless,
    DefaultBrushPreset::Mechanical,
    DefaultBrushPreset::Drafting4H,
    DefaultBrushPreset::ColorLead,
    DefaultBrushPreset::PointyPencil,
    DefaultBrushPreset::ShadingPencil,
    DefaultBrushPreset::Charcoal,
    DefaultBrushPreset::DeepCharcoal,
    DefaultBrushPreset::LightCharcoal,
    DefaultBrushPreset::Crayon,
    DefaultBrushPreset::GPen,
    DefaultBrushPreset::MaruPen,
    DefaultBrushPreset::KaburaPen,
    DefaultBrushPreset::Monoline,
    DefaultBrushPreset::RoughGPen,
    DefaultBrushPreset::FountainPen,
    DefaultBrushPreset::CalligraphyPen,
    DefaultBrushPreset::AntiquePen,
    DefaultBrushPreset::RealisticPen,
    DefaultBrushPreset::Fude,
    DefaultBrushPreset::FlyingWhite,
    DefaultBrushPreset::WetInk,
    DefaultBrushPreset::BlottyInk,
    DefaultBrushPreset::BrushedInk,
    DefaultBrushPreset::BristlePaintbrush,
    DefaultBrushPreset::Chalk,
    DefaultBrushPreset::TexturedFlat,
    DefaultBrushPreset::DryScumble,
    DefaultBrushPreset::PastelBlock,
    DefaultBrushPreset::TransparentGlaze,
    DefaultBrushPreset::FloodedReedPen,
    DefaultBrushPreset::DryChiselMarker,
    DefaultBrushPreset::LeanOilWash,
    DefaultBrushPreset::Eraser,
    DefaultBrushPreset::BlockEraser,
    DefaultBrushPreset::HardEraser,
    DefaultBrushPreset::PermanentFineMarker,
    DefaultBrushPreset::CharcoalPencil,
    DefaultBrushPreset::PastelPencil,
    DefaultBrushPreset::FineDaggerAirbrush,
    DefaultBrushPreset::BlottyInkFlooded,
];

pub(crate) fn dry_brush(preset: DefaultBrushPreset) -> BrushSnapshot {
    use DefaultBrushPreset::*;
    let pose = |radii, relief| BrushDryPose { radii, relief };
    let (diameter, flow, paper, loading, softness, corner, poses) = match preset {
        Pencil => (14., 0.70, 0.55, 0.65, 0.14, 0., [
            pose([0.65, 0.65], [0., 0.55, 0.]), pose([1., 0.65], [0., 0.33, 0.25]),
            pose([4.8, 1.2], [0.03, 0.16, 0.43])]),
        GrainPencil => (24., 0.90, 1.05, 0.55, 0.26, 0., [
            pose([0.65, 0.65], [0.03, 0.65, 0.]), pose([1., 0.72], [0.05, 0.42, 0.30]),
            pose([4.0, 1.15], [0.08, 0.20, 0.55])]),
        Woodless => (36., 1.0, 0.7, 0.12, 0.26, 0., [
            pose([0.65, 0.65], [0., 0.4, 0.1]), pose([1., 0.75], [0., 0.15, 0.25]),
            pose([4.6, 1.35], [0.03, 0.06, 0.45])]),
        Mechanical => (6., 0.68, 0.16, 0.60, 0.18, 0., [
            pose([0.8, 0.8], [0., 0.2, 0.]), pose([1., 0.85], [0., 0.2, 0.05]),
            pose([1.2, 0.9], [0.02, 0.2, 0.1])]),
        Drafting4H => (6., 0.76, 0.28, 0.58, 0.14, 0., [
            pose([0.78, 0.78], [0., 0.22, 0.02]), pose([1., 0.85], [0.006, 0.21, 0.08]),
            pose([1.42, 0.92], [0.045, 0.2, 0.26])]),
        ColorLead => (26., 0.88, 0.55, 0.22, 0.20, 0., [
            pose([0.85, 0.85], [0., 0.35, 0.1]), pose([1., 0.95], [0., 0.22, 0.2]),
            pose([2.8, 1.15], [0.03, 0.1, 0.4])]),
        PointyPencil => (10., 0.70, 0.5, 0.60, 0.14, 0., [
            pose([0.55, 0.55], [0., 0.95, 0.]), pose([0.9, 0.5], [0., 0.8, 0.]),
            pose([5., 0.8], [0.05, 0.35, 0.45])]),
        ShadingPencil => (37., 0.63, 1.35, 0.65, 0.05, 0., [
            pose([0.28, 0.28], [0., 0.7, 0.]), pose([1., 0.55], [0.04, 0.3, 0.3]),
            pose([2.6, 0.8], [0.10, 0.08, 0.6])]),
        Charcoal => (24., 0.85, 1.6, 0.55, 0.05, 0., [
            pose([0.65, 0.65], [0.06, 0.5, 0.25]), pose([1., 0.65], [0.09, 0.15, 0.6]),
            pose([2., 0.8], [0.14, 0.07, 0.75])]),
        DeepCharcoal => (72., 0.98, 1.25, 0.12, 0.15, 0., [
            pose([0.75, 0.75], [0., 0.3, 0.1]), pose([1., 1.0], [0., 0.08, 0.3]),
            pose([2.4, 1.35], [0.04, 0.04, 0.5])]),
        LightCharcoal => (72., 0.72, 0.95, 0.38, 0.17, 0., [
            pose([0.75, 0.75], [0.04, 0.4, 0.2]), pose([1., 1.0], [0.05, 0.22, 0.4]),
            pose([2.4, 1.35], [0.08, 0.08, 0.55])]),
        Chalk => (46., 0.75, 1.0, 0.05, 0.10, 0., [
            pose([1.0, 0.8], [0., 0.6, 0.]), pose([1.6, 1.0], [0., 0.45, 0.1]),
            pose([1.8, 1.05], [0., 0.4, 0.1])]),
        PastelBlock => (90., 0.85, 1.35, 0.50, 0.16, 0.6, [
            pose([1.0, 0.62], [0.06, 0.30, 0.]), pose([1.95, 1.2], [0.06, 0.30, 0.]),
            pose([2.6, 1.2], [0.06, 0.30, 0.])]),
        Crayon => (28., 0.70, 0.9, 0.30, 0.30, 0., [
            pose([0.8, 0.8], [0., 0.5, 0.1]), pose([1., 0.85], [0., 0.3, 0.3]),
            pose([2.4, 1.0], [0.03, 0.1, 0.6])]),
        _ => unreachable!(),
    };
    let writing = poses[1].radii[0].max(poses[1].radii[1]);
    let poses = poses.map(|mut p| { p.radii = p.radii.map(|v| v / writing); p });
    let minimum_size = match preset {
        Mechanical => 0.85,
        PastelBlock => 0.80,
        Chalk | Crayon => 0.75,
        ColorLead => 0.70,
        ShadingPencil => 0.65,
        LightCharcoal => 0.60,
        Charcoal => 0.55,
        DeepCharcoal => 0.50,
        Drafting4H => 0.42,
        Woodless => 0.40,
        GrainPencil => 0.25,
        PointyPencil => 0.10,
        _ => 0.15,
    };
    let color_rgba_linear = match preset {
        ColorLead => [0.479, 0.051, 0.027, 1.],
        _ => [0.014, 0.013, 0.012, 1.],
    };
    let paper_id = match preset {
        DeepCharcoal => Some("washi"),
        LightCharcoal => Some("newsprint"),
        Chalk => Some("cold_press"),
        _ => None,
    };
    let opacity = match preset {
        Crayon => 0.88,
        Drafting4H => 0.64,
        _ => 1.,
    };
    let size_mapping = BrushMapping { output_scale: 1.-minimum_size, output_bias: minimum_size,
        ..BrushMapping::pressure_size() };
    let mappings = if preset == Drafting4H {
        Arc::from([size_mapping, speed(BrushTarget::Flow, 1., 0.6, [100., 650.])])
    } else {
        Arc::from([size_mapping])
    };
    let taper = if preset == Drafting4H {
        BrushTaper { mode: TaperMode::Auto, pointiness: 0.74, proportional_shares: [0.05, 0.24], ..Default::default() }
    } else {
        Default::default()
    };
    BrushSnapshot {
        diameter, opacity, flow, hardness: 1., seed: 0x4452_594d,
        color_rgba_linear,
        grain: Some(paper_id.map_or_else(|| crate::presets::paper_grain(1.), |id| crate::presets::fixed_paper_grain(id, 1.))),
        contact: Some(BrushContact { paper, pressure_gain: 1.,
            dry: Some(BrushDryMedia { poses, softness, loading, corner,
                relief_offset: if preset == PointyPencil { 0.65 } else { 0. } }), ..Default::default() }),
        rendering: BrushRendering { accumulation: BrushAccumulation::Flow, ..Default::default() },
        mappings,
        taper,
        ..Default::default()
    }
}

pub(crate) fn bristle_paintbrush() -> BrushSnapshot {
    BrushSnapshot {
        diameter: 92.,
        opacity: 1.,
        flow: 1.,
        color_rgba_linear: [0.12, 0.025, 0.012, 1.],
        seed: 0x4252_4953,
        grain: Some(crate::presets::paper_grain(0.6)),
        contact: Some(BrushContact {
            bristles: Some(BrushBristles::default()),
            paper: 1.,
            ..Default::default()
        }),
        shape: BrushShape {
            follow_twist: 1.,
            ..Default::default()
        },
        rendering: BrushRendering {
            accumulation: BrushAccumulation::Uniform,
            ..Default::default()
        },
        mappings: Arc::from([]),
        ..Default::default()
    }
}

pub(crate) const PEN_HARDNESS: f32 = 0.96;
pub(crate) const PEN_FLOW: f32 = 1.0;

pub(crate) fn contact_brush(preset: DefaultBrushPreset) -> BrushSnapshot {
    use DefaultBrushPreset::*;
    let mut model = BrushContact::default();
    let mut brush = BrushSnapshot {
        diameter: 18.0,
        color_rgba_linear: [0.006, 0.006, 0.006, 1.0],
        flow: PEN_FLOW,
        hardness: PEN_HARDNESS,
        spacing: 0.18,
        seed: 0x434f_4e54,
        rendering: BrushRendering {
            accumulation: BrushAccumulation::Uniform,
            ..Default::default()
        },
        mappings: Arc::from([BrushMapping {
            curve: BrushCurve {
                samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(1.2)),
            },
            output_scale: 0.99,
            output_bias: 0.01,
            ..BrushMapping::pressure_size()
        }]),
        ..Default::default()
    };
    match preset {
        GPen => {}
        MaruPen => {
            brush.diameter = 10.0;
            brush.hardness = 0.98;
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve {
                    samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(1.55)),
                },
                output_scale: 0.96,
                output_bias: 0.04,
                ..BrushMapping::pressure_size()
            }]);
        }
        KaburaPen => {
            brush.diameter = 44.0;
            brush.hardness = 0.98;
            brush.spacing = 0.12;
            brush.shape.follow_direction = 1.0;
            brush.taper = BrushTaper {
                mode: TaperMode::Auto,
                pointiness: 0.55,
                proportional_shares: [0.22, 0.26],
                ..brush.taper
            };
            brush.mappings = Arc::from([
                BrushMapping {
                    curve: BrushCurve {
                        samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(0.8)),
                    },
                    output_scale: 0.93,
                    output_bias: 0.07,
                    ..BrushMapping::pressure_size()
                },
                BrushMapping {
                    sensor: BrushSensor::Speed,
                    target: BrushTarget::Diameter,
                    combine: BrushCombine::Multiply,
                    input_min: 300.0,
                    input_max: 780.0,
                    output_scale: -0.10,
                    output_bias: 1.0,
                    curve: BrushCurve::LINEAR,
                },
            ]);
        }
        Monoline => {
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve { samples: [1.0; BRUSH_CURVE_SAMPLES] },
                output_scale: 1.0,
                output_bias: 0.0,
                ..BrushMapping::pressure_size()
            }]);
        }
        RoughGPen => {
            model.edge_roughness = 0.3;
            model.edge_scale = 1.7;
        }
        FountainPen => {
            brush.diameter = 42.0;
            brush.color_rgba_linear = [0.014, 0.028, 0.102, 1.0];
            brush.aspect = 2.1;
            brush.angle_radians = -0.58;
            brush.shape.follow_direction = 0.0;
            brush.hardness = 0.94;
            model.edge_roughness = 0.04;
            model.edge_scale = 1.2;
            model.pooling = 0.30;
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve::LINEAR,
                output_scale: 0.86,
                output_bias: 0.14,
                ..BrushMapping::pressure_size()
            }]);
        }
        CalligraphyPen => {
            brush.diameter = 15.5;
            brush.aspect = 4.5;
            brush.angle_radians = -0.65;
            // A held, angled nib changes width with drawing direction.
            brush.shape.follow_direction = 0.0;
            brush.hardness = 0.95;
            model.edge_roughness = 0.03;
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve::LINEAR,
                output_scale: 0.2,
                output_bias: 0.8,
                ..BrushMapping::pressure_size()
            }]);
        }
        FloodedReedPen => {
            brush.diameter = 17.5;
            brush.aspect = 2.7;
            brush.angle_radians = -0.6;
            brush.hardness = 0.88;
            brush.spacing = 0.1;
            model.edge_roughness = 0.56;
            model.edge_scale = 2.6;
            model.pooling = 1.0;
            model.depletion = 0.0012;
            brush.rendering = BrushRendering {
                blend_mode: BrushBlendMode::Multiply,
                edge_width: 2.6,
                edge_after_stroke: true,
                wet_edge: 0.85,
                burnt_edge: 0.65,
                ..brush.rendering
            };
            brush.mappings = Arc::from([
                BrushMapping {
                    curve: BrushCurve { samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(1.18)) },
                    output_scale: 0.935,
                    output_bias: 0.065,
                    ..BrushMapping::pressure_size()
                },
                BrushMapping {
                    sensor: BrushSensor::Speed,
                    target: BrushTarget::Flow,
                    input_min: 180.0,
                    input_max: 800.0,
                    curve: BrushCurve { samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(0.95)) },
                    output_scale: -0.035,
                    output_bias: 1.0,
                    ..BrushMapping::pressure_size()
                },
            ]);
        }
        AntiquePen => {
            brush.diameter = 26.0;
            brush.aspect = 1.5;
            brush.angle_radians = -0.6;
            model.edge_roughness = 0.23;
            model.edge_scale = 2.8;
            model.fiber_strength = 0.3;
            model.fibers = 5.0;
            model.depletion = 0.004;
        }
        RealisticPen => {
            brush.diameter = 12.0;
            brush.hardness = 0.88;
            model.edge_roughness = 0.11;
            model.edge_scale = 0.9;
            model.pooling = 0.35;
        }
        Fude => {
            brush.diameter = 72.0;
            brush.hardness = 0.97;
            model.edge_roughness = 0.02;
            model.edge_scale = 1.4;
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve {
                    samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(1.35)),
                },
                output_scale: 0.975,
                output_bias: 0.025,
                ..BrushMapping::pressure_size()
            }]);
        }
        FlyingWhite => {
            brush.diameter = 70.0;
            brush.hardness = 0.88;
            brush.aspect = 0.8;
            brush.shape.follow_direction = 1.0;
            model.fibers = 36.0;
            model.fiber_strength = 1.0;
            model.depletion = 0.03;
            model.edge_roughness = 0.06;
            model.edge_scale = 2.0;
            brush.mappings = Arc::from([BrushMapping {
                curve: BrushCurve {
                    samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(0.6)),
                },
                output_scale: 0.94,
                output_bias: 0.06,
                ..BrushMapping::pressure_size()
            }]);
        }
        WetInk => {
            brush.diameter = 38.0;
            brush.hardness = 0.82;
            brush.opacity = 1.0;
            brush.spacing = 0.12;
            brush.shape.follow_direction = 1.0;
            model.edge_roughness = 0.22;
            model.edge_scale = 2.0;
            model.pooling = 1.0;
            brush.mappings = Arc::from([
                BrushMapping {
                    curve: BrushCurve {
                        samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(1.15)),
                    },
                    output_scale: 0.99,
                    output_bias: 0.01,
                    ..BrushMapping::pressure_size()
                },
                BrushMapping {
                    sensor: BrushSensor::Speed,
                    target: BrushTarget::Diameter,
                    combine: BrushCombine::Multiply,
                    input_min: 280.0,
                    input_max: 750.0,
                    output_scale: -0.16,
                    output_bias: 1.0,
                    curve: BrushCurve::LINEAR,
                },
                BrushMapping {
                    sensor: BrushSensor::StrokeDistance,
                    target: BrushTarget::Diameter,
                    combine: BrushCombine::Multiply,
                    input_min: 520.0,
                    input_max: 960.0,
                    output_scale: -0.14,
                    output_bias: 1.0,
                    curve: BrushCurve::LINEAR,
                },
            ]);
        }
        BlottyInk => {
            brush.diameter = 46.0;
            brush.hardness = 0.86;
            model.edge_roughness = 0.8;
            model.edge_scale = 8.0;
            model.edge_relative = model.edge_scale / brush.diameter;
            model.pooling = 0.8;
        }
        BlottyInkFlooded => {
            let swept = |sensor, input: [f32; 2], target, start, end, power| BrushMapping {
                sensor,
                input_min: input[0],
                input_max: input[1],
                ..pressure(target, start, end, power)
            };
            brush.diameter = 54.0;
            brush.hardness = 0.93;
            brush.spacing = 0.1;
            brush.shape = BrushShape { follow_tilt: 1.0, size_jitter: 0.1, ..Default::default() };
            model.edge_roughness = 1.0;
            model.edge_scale = 8.91;
            model.edge_relative = 0.165;
            model.pooling = 1.0;
            brush.mappings = Arc::from([
                pressure(BrushTarget::Diameter, 0.06, 1.0, 1.08),
                swept(BrushSensor::Speed, [125.0, 680.0], BrushTarget::Diameter, 1.0, 0.65, 1.15),
                swept(BrushSensor::TiltMagnitude, [0.2, 1.0], BrushTarget::Diameter, 1.0, 1.52, 1.25),
                swept(BrushSensor::TiltMagnitude, [0.2, 1.0], BrushTarget::Aspect, 1.0, 1.42, 1.25),
                swept(BrushSensor::StrokeDistance, [0.0, 720.0], BrushTarget::Diameter, 1.0, 0.67, 0.74),
            ]);
        }
        PermanentFineMarker => {
            brush.diameter = 8.0;
            brush.flow = 0.98;
            brush.rendering.blend_mode = BrushBlendMode::Multiply;
            model.edge_roughness = 0.01;
            model.edge_scale = 0.7;
            model.fibers = 10.0;
            model.pooling = 0.01;
            brush.mappings = Arc::from([size(1.0, 1.0), flow(0.95, 1.05, 1.0), speed(BrushTarget::Diameter, 1.16, 1.0, [0.0, 85.0])]);
        }
        FineDaggerAirbrush => {
            brush.color_rgba_linear = [0.04, 0.12, 0.42, 1.0];
            brush.diameter = 62.0;
            brush.flow = 0.91;
            brush.opacity = 0.96;
            brush.hardness = 0.23;
            brush.spacing = 0.1;
            brush.seed = 0x4149_5242;
            model.pressure_gain = 1.0;
            brush.mappings = Arc::from([
                pressure(BrushTarget::Diameter, 0.035, 1.0, 0.94),
                flow(0.4, 1.0, 0.75),
                speed(BrushTarget::Flow, 1.0, 0.68, [110.0, 600.0]),
                speed(BrushTarget::Diameter, 1.0, 0.58, [110.0, 600.0]),
            ]);
        }
        BrushedInk => {
            brush.diameter = 52.0;
            brush.hardness = 0.84;
            brush.aspect = 0.72;
            brush.shape.follow_direction = 1.0;
            model.fibers = 22.0;
            model.fiber_strength = 0.94;
            model.depletion = 0.012;
            model.edge_roughness = 0.18;
            model.edge_scale = 2.0;
        }
        _ => unreachable!("only contact presets use the contact model"),
    }
    brush.contact = Some(model);
    brush
}

pub(crate) fn block_eraser() -> BrushSnapshot {
    BrushSnapshot {
        diameter: 140.0,
        color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
        hardness: 1.0,
        flow: 1.0,
        aspect: 2.5,
        seed: 0x424c_4f43,
        contact: Some(BrushContact { rectangular: true, ..Default::default() }),
        rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, ..Default::default() },
        mappings: Arc::from([]),
        ..Default::default()
    }
}

pub(crate) fn dry_pencil(preset: DefaultBrushPreset) -> BrushSnapshot {
    let pose = |radii, relief| BrushDryPose { radii, relief };
    let charcoal = BrushSnapshot {
        diameter: 18.0,
        color_rgba_linear: [0.014, 0.013, 0.012, 1.0],
        flow: 0.98,
        hardness: 1.0,
        seed: 0x4452_594d,
        grain: Some(crate::presets::fixed_paper_grain("ingres", 1.0)),
        shape: BrushShape { follow_tilt: 1.0, ..Default::default() },
        contact: Some(BrushContact {
            paper: 0.48,
            pressure_gain: 1.0,
            dry: Some(BrushDryMedia {
                poses: [pose([0.55, 0.55], [0.0, 0.15, 0.3]), pose([0.92, 0.66], [0.015, 0.17, 0.32]), pose([2.45, 0.87], [0.025, 0.09, 0.46])],
                softness: 0.065,
                loading: 0.65,
                corner: 0.0,
                relief_offset: 0.0,
            }),
            ..Default::default()
        }),
        mappings: Arc::from([size(0.44, 1.0), pressure(BrushTarget::Flow, 0.32, 1.0, 0.65), speed(BrushTarget::Flow, 1.0, 0.78, [110.0, 600.0])]),
        ..Default::default()
    };
    match preset {
        DefaultBrushPreset::CharcoalPencil => charcoal,
        DefaultBrushPreset::PastelPencil => BrushSnapshot {
            diameter: 22.0,
            color_rgba_linear: [0.479, 0.051, 0.027, 1.0],
            grain: Some(crate::presets::fixed_paper_grain("pastel_paper", 1.0)),
            contact: Some(BrushContact {
                paper: 0.48,
                pressure_gain: 1.0,
                dry: Some(BrushDryMedia {
                    poses: [pose([0.57, 0.53], [0.02, 0.28, 0.04]), pose([0.92, 0.58], [0.035, 0.22, 0.17]), pose([2.24, 0.77], [0.035, 0.12, 0.3])],
                    softness: 0.085,
                    loading: 0.5,
                    corner: 0.52,
                    relief_offset: 0.0,
                }),
                ..Default::default()
            }),
            mappings: Arc::from([size(0.42, 1.0), pressure(BrushTarget::Flow, 0.38, 1.0, 0.7), speed(BrushTarget::Flow, 1.0, 0.73, [110.0, 600.0])]),
            ..charcoal
        },
        _ => unreachable!("only the dry pencils use this contact"),
    }
}

pub(crate) fn flat_contact(preset: DefaultBrushPreset) -> BrushSnapshot {
    use DefaultBrushPreset::*;
    let response = |sensor, target, input: [f32; 2], start: f32, end: f32| BrushMapping {
        sensor,
        target,
        combine: BrushCombine::Multiply,
        input_min: input[0],
        input_max: input[1],
        output_bias: start,
        output_scale: end - start,
        curve: BrushCurve::LINEAR,
    };
    let pressure = |target, light| response(BrushSensor::Pressure, target, [0.0, 1.0], light, 1.0);
    let lean = |aspect| response(BrushSensor::TiltMagnitude, BrushTarget::Aspect, [0.0, 1.0], 1.0, aspect);
    let speed = |input, flow| response(BrushSensor::Speed, BrushTarget::Flow, input, 1.0, flow);
    let shape = BrushShape { follow_tilt: 1.0, ..Default::default() };
    match preset {
        DryChiselMarker => BrushSnapshot {
            diameter: 46.0,
            aspect: 3.4,
            angle_radians: -0.7,
            flow: 0.86,
            opacity: 0.85,
            hardness: 0.93,
            spacing: 0.02,
            shape,
            grain: Some(crate::presets::fixed_paper_grain("bristol", 1.0)),
            contact: Some(BrushContact {
                depletion: 0.055,
                edge_roughness: 0.065,
                edge_scale: 1.7,
                fiber_strength: 0.95,
                fibers: 12.0,
                paper: 0.63,
                pressure_gain: 0.8,
                ..Default::default()
            }),
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Uniform,
                blend_mode: BrushBlendMode::Multiply,
                ..Default::default()
            },
            mappings: Arc::from([pressure(BrushTarget::Diameter, 0.88), lean(0.77), speed([120.0, 600.0], 0.82)]),
            ..Default::default()
        },
        LeanOilWash => BrushSnapshot {
            diameter: 120.0,
            aspect: 2.0,
            flow: 0.94,
            opacity: 0.67,
            hardness: 0.91,
            spacing: 0.035,
            shape: BrushShape { rotation_jitter: 0.06, ..shape },
            grain: Some(crate::presets::fixed_paper_grain("canvas", 1.0)),
            contact: Some(BrushContact {
                depletion: 0.012,
                edge_roughness: 0.1,
                edge_scale: 3.2,
                fiber_strength: 0.38,
                fibers: 13.0,
                paper: 0.4,
                pressure_gain: 0.86,
                ..Default::default()
            }),
            mappings: Arc::from([
                pressure(BrushTarget::Diameter, 0.48),
                pressure(BrushTarget::Flow, 0.28),
                speed([118.0, 650.0], 0.34),
                lean(0.62),
            ]),
            ..Default::default()
        },
        _ => unreachable!("only flat contact media use this recipe"),
    }
}

pub(crate) fn dry_material(preset: DefaultBrushPreset) -> BrushContact {
    use DefaultBrushPreset::*;
    match preset {
        TexturedFlat => BrushContact {
            fibers: 32.,
            fiber_strength: 0.78,
            depletion: 0.001,
            edge_roughness: 0.,
            edge_scale: 1.7,
            paper: 0.15,
            pressure_gain: 0.85,
            ..Default::default()
        },
        DryScumble => BrushContact {
            paper: 1.,
            pressure_gain: 0.25,
            fiber_strength: 0.35,
            fibers: 17.,
            edge_roughness: 0.15,
            ..Default::default()
        },
        TransparentGlaze => BrushContact::default(),
        _ => unreachable!("only continuous dry presets use this material"),
    }
}

#[cfg(test)]
mod vector_line_tests {
    use super::*;
    #[test]
    fn only_solid_round_contact_pens_draw_vector_lines() {
        assert!(contact_brush(DefaultBrushPreset::GPen).draws_vector_lines());
        assert!(contact_brush(DefaultBrushPreset::Monoline).draws_vector_lines());
        assert!(contact_brush(DefaultBrushPreset::Monoline).mappings.iter().all(|mapping| mapping.curve.samples == [1.0; BRUSH_CURVE_SAMPLES]
            && mapping.output_scale == 1.0 && mapping.output_bias == 0.0), "Monoline keeps one width");
        for preset in [DefaultBrushPreset::RoughGPen, DefaultBrushPreset::CalligraphyPen, DefaultBrushPreset::BrushedInk, DefaultBrushPreset::WetInk] {
            assert!(!contact_brush(preset).draws_vector_lines(), "{preset:?}");
        }
        assert!(!BrushSnapshot::default().draws_vector_lines());
    }
}
