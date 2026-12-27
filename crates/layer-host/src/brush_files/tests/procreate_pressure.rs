use super::procreate_brush_with_curves;
use layer_core::{BrushSnapshot, Point, StrokeId, StrokePoint};
use layer_engine::DabGenerator;
use layer_core::{SourceTarget, Stroke, StrokeTool, authored::PaintHandle, color::RgbSpace};
use layer_render::Dab;

type Field = (&'static str, f64);
type Curve<'a> = (&'static str, &'a [(f64, f64)]);

fn import(fields: &[Field], curves: &[Curve<'_>]) -> BrushSnapshot {
    let shape = layer_core::tip_masks::encode_tip_png(8, 8, &[255; 64]).unwrap();
    let mut values = vec![("minSize", 0.), ("maxSize", 0.25), ("paintSize", 1.),
        ("paintOpacity", 1.), ("plotSpacingVersion", 1.), ("plotSpacing", 0.1),
        ("dynamicsPressureSize", 0.), ("dynamicsPressureOpacity", 0.),
        ("plotSmoothing", 0.), ("shapeRoundness", 1.), ("shapeOrientation", 1.)];
    values.retain(|(name, _)| !fields.iter().any(|f| f.0 == *name));
    values.extend_from_slice(fields);
    let pack = procreate_brush_with_curves(values, curves, &[("Shape.png", &shape)]);
    let brush = pack.to_snapshot().unwrap();
    assert!(brush.is_stamp());
    brush
}

fn at(pressure: f32) -> StrokePoint {
    StrokePoint { position: Point { x: 96., y: 96. }, pressure, elapsed_micros: 0, tilt: [0.; 2], twist: 0. }
}

fn down(brush: &BrushSnapshot, id: u64, sample: StrokePoint) -> Vec<Dab> {
    let mut g = DabGenerator::default();
    g.reset_for_stroke(StrokeId(id), brush);
    g.set_barrel_twist(true);
    let mut dabs = Vec::new();
    g.append(sample, brush, &mut dabs);
    assert!(!dabs.is_empty());
    dabs
}

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() <= 0.0005, "got {actual}, expected {expected}");
}

fn line(id:u64, b:&BrushSnapshot, positions:&[(f32,f32)]) -> Vec<Dab> {
    let points:Vec<_>=positions.iter().enumerate().map(|(i,&(x,y))| StrokePoint {
        position:Point{x:64.25+x,y:64.25+y}, pressure:1., tilt:[0.;2], twist:0., elapsed_micros:4000*i as u32,
    }).collect();
    let mut s=Stroke::new(StrokeId(id),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,b.clone(),points).unwrap();
    s.pen_up=true;
    let mut d=Vec::new();
    DabGenerator::generate(&s,RgbSpace::Srgb,&mut d);
    d
}

fn pair(b: &BrushSnapshot, hit: &Dab) -> (f32, f32) {
    layer_render::stamp_dab_flow_cap(b.rendering.accumulation, hit)
}

fn mark(b: &BrushSnapshot, p: f32) -> (f32, f32) {
    pair(b, &down(b, 7, at(p))[0])
}

#[test]
fn signed_pressure() {
    for (value, f) in [(-0.6, 0.85f32), (0.6, 0.55)] {
        let b = import(&[("dynamicsPressureSize", value), ("dynamicsPressureOpacity", value)], &[]);
        let hit = down(&b, 1, at(0.25))[0];
        near(hit.radii[0], 32. * f);
        near(pair(&b, &hit).0, f.powf(2.5));
    }
}

#[test]
fn rest_speed_before_easing() {
    let b = import(&[("dynamicsSpeedSize", -0.5), ("dynamicsSpeedOpacity", -0.4),
        ("dynamicsPressureOpacity", -0.5), ("dynamicsGlazedFlow", 0.75)], &[]);
    let d = down(&b, 2, at(0.5))[0];
    near(d.radii[0], 16.);
    near(pair(&b, &d).0, (0.6f32 * 0.75 * 0.75).powf(2.5));
}

#[test]
fn opacity_uses_its_own_reach() {
    let b = import(&[("dynamicsTiltAngle", 0.), ("opacityTiltAngle", 1.),
        ("dynamicsTiltOpacity", 0.8)], &[]);
    let r = 1. - (0.5f32 - 0.19099) / 0.80901;
    let sample = StrokePoint { tilt: [std::f32::consts::FRAC_PI_4, 0.], ..at(1.) };
    near(pair(&b, &down(&b, 3, sample)[0]).0, (1. - 0.8 * r.sqrt()).powf(2.5));
}

#[test]
fn reverse_range_is_directed() {
    let b = import(&[("paintOpacity", 0.25), ("minOpacity", 0.8), ("maxOpacity", 0.4),
        ("dynamicsPressureOpacity", 1.), ("dynamicsGlazedFlow", 0.6)], &[]);
    near(layer_render::DabStyle::for_brush(&b, StrokeTool::Brush).opacity, 0.7);
    near(mark(&b, 0.5).0, 0.68f32.powf(2.5));
}

#[test]
fn recursion_precedes_the_pressure_range() {
    for (mix, slider, rest) in [(1., 1., 0.125f32), (0., 0.35, 0.5)] {
        let b = import(&[("paintOpacity", 0.25), ("minOpacity", 0.2), ("maxOpacity", 0.8),
            ("renderingRecursiveMixing", mix), ("dynamicsGlazedFlow", 0.5),
            ("dynamicsPressureOpacity", 0.8)], &[]);
        near(layer_render::DabStyle::for_brush(&b, StrokeTool::Brush).opacity, slider);
        near(mark(&b, 0.25).0, (0.2 + 0.6 * rest * 0.4).powf(2.5));
    }
}

#[test]
fn zero_control_keeps_the_alpha_floor() {
    let b = import(&[("dynamicsPressureOpacity", 1.)], &[]);
    let alpha = mark(&b, 0.).0;
    assert!((alpha - 0.00001).abs() < 0.0000001, "{alpha}");
}

#[test]
fn pressure_flow_is_a_separate_ceiling() {
    let quarter = [(0., 0.25), (1., 0.25)];
    for (max, modulated) in [(1., 1.), (0., 1.), (1., 0.), (0., 0.)] {
        let b = import(&[("renderingMaxTransfer", max), ("renderingModulatedTransfer", modulated),
            ("dynamicsGlazedFlow", 0.7), ("dynamicsPressureOpacityTransfer", 0.8)],
            &[("dynamicsPressureTransferModulationCurve", &quarter)]);
        let (flow, ceiling) = mark(&b, 0.8);
        let capped = max * modulated == 1.;
        near(flow, 0.7f32.powf(2.5) * if capped { 1. } else { 0.4 });
        near(ceiling, if capped { 0.4 } else { 1. });
    }
}

#[test]
fn negative_transfer_saturates() {
    let b = import(&[("dynamicsPressureOpacityTransfer", -0.8)], &[]);
    near(mark(&b, 0.25).0, 1.);
}

#[test]
fn runout_uses_unscattered_length() {
    let clean = import(&[("dynamicsFalloff", 0.6)], &[]);
    let scattered = import(&[("dynamicsFalloff", 0.6), ("plotJitter", 0.45)], &[]);
    let path = [(0., 0.), (120., 0.)];
    let a = line(9, &clean, &path);
    let b = line(9, &scattered, &path);
    assert_eq!(a.len(), b.len());
    assert!(a.len() >= 7);
    assert!(a.iter().zip(&b).any(|(x, y)| x.center != y.center));
    for (d, moved) in a.iter().zip(&b) {
        let expected = 1. - 0.6 * ((d.center.x - 64.25).max(0.) / 33.).cbrt();
        near(pair(&clean, d).0, expected);
        near(pair(&scattered, moved).0, expected);
    }
}

#[test]
fn jitter_belongs_to_each_copy_after_easing() {
    let fields = [("shapeCount", 1.), ("dynamicsGlazedFlow", 0.8), ("dynamicsJitterOpacity", 0.75)];
    let b = import(&fields, &[]);
    let base = 0.8f32.powf(2.5);
    let mut bins = [0usize; 4];
    for id in 1..=512 {
        let hits = down(&b, id, at(0.5));
        assert_eq!(hits.len(), 16);
        let mut range = [1f32, 0.];
        for hit in hits {
            let u = (1. - pair(&b, &hit).0 / base) / 0.75;
            assert!((-0.00001..=1.00001).contains(&u), "{u}");
            bins[((u * 4.) as usize).min(3)] += 1;
            range = [range[0].min(u), range[1].max(u)];
        }
        assert!(range[1] - range[0] > 0.05, "{range:?}");
    }
    assert!(bins.iter().all(|n| (1792..2304).contains(n)), "{bins:?}");
}

#[test]
fn jitter_graph_can_null_the_copy_draw() {
    let zero = [(0., 0.), (1., 0.)];
    let b = import(&[("shapeCount", 1.), ("dynamicsJitterOpacity", 1.)],
        &[("dynamicsPressureOpacityJitterCurve", &zero)]);
    for d in down(&b, 13, at(0.6)) {
        near(pair(&b, &d).0, 1.);
    }
}

#[test]
fn edge_zero_glazed_flow_with_minimum() {
    let b = import(&[("minOpacity", 0.4), ("maxOpacity", 0.8), ("dynamicsGlazedFlow", 0.)], &[]);
    let style = layer_render::DabStyle::for_brush(&b, StrokeTool::Brush);
    near(style.opacity, 0.8);
    near(mark(&b, 1.).0, 0.4_f32.powf(2.5));
}

#[test]
fn equal_opacity_limits_import_at_full_strength() {
    for limit in [0.4_f32, 1.] {
        for recursive in [0., 1.] {
            for flow in [0., 0.24, 1.] {
                let b = import(&[("minOpacity", limit.into()), ("maxOpacity", limit.into()), ("dynamicsGlazedFlow", flow),
                    ("renderingRecursiveMixing", recursive), ("dynamicsPressureOpacity", 0.5)], &[]);
                near(b.flow, 1.);
                for pressure in [0.2, 1.] { near(mark(&b, pressure).0, limit.powf(2.5)); }
            }
        }
    }
    near(import(&[("minOpacity", 0.4), ("maxOpacity", 0.8), ("dynamicsGlazedFlow", 0.5)], &[]).flow, 0.5_f32.powf(2.5));
}

#[test]
fn edge_recursive_zero_range_endpoint() {
    let b = import(&[("minOpacity", 0.8), ("maxOpacity", 0.), ("paintOpacity", 1.),
        ("renderingRecursiveMixing", 1.), ("dynamicsGlazedFlow", 0.5)], &[]);
    near(layer_render::DabStyle::for_brush(&b, StrokeTool::Brush).opacity, 1.);
    near(mark(&b, 1.).0, 0.4_f32.powf(2.5));
}

#[test]
fn edge_small_nonzero_glazed_flow_with_minimum() {
    let b = import(&[("minOpacity", 0.4), ("maxOpacity", 0.8), ("dynamicsGlazedFlow", 0.001)], &[]);
    near(mark(&b, 1.).0, 0.4004_f32.powf(2.5));
}

#[test]
fn edge_recursive_small_nonzero_range_endpoint() {
    let b = import(&[("minOpacity", 0.8), ("maxOpacity", 0.001), ("paintOpacity", 1.),
        ("renderingRecursiveMixing", 1.), ("dynamicsGlazedFlow", 0.5)], &[]);
    near(layer_render::DabStyle::for_brush(&b, StrokeTool::Brush).opacity, 1.);
    near(mark(&b, 1.).0, 0.4005_f32.powf(2.5));
}
