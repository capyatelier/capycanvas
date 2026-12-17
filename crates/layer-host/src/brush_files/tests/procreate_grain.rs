use super::procreate_brush_with_curves;
use layer_core::{BrushSnapshot, Point, StrokeId, StrokePoint};
use layer_engine::DabGenerator;
use layer_render::Dab;

const HALF_RESPONSE: f32 = 512.0 / 1023.0;

type Field = (&'static str, f64);
type Curve<'a> = (&'static str, &'a [(f64, f64)]);

fn import(fields: &[Field], curves: &[Curve<'_>]) -> BrushSnapshot {
    let shape = layer_core::tip_masks::encode_tip_png(8, 8, &[255; 64]).unwrap();
    let grain = layer_core::tip_masks::encode_tip_png(8, 8, &(0..64).map(|x| x * 3).collect::<Vec<u8>>()).unwrap();
    let mut values = vec![("textureApplication", 0.), ("textureOffsetJitter", 0.), ("textureScale", 1.),("minSize", 0.), ("maxSize", 0.25), ("paintSize", 1.),
        ("paintOpacity", 1.), ("plotSpacingVersion", 1.), ("plotSpacing", 0.1),
        ("dynamicsPressureSize", 0.), ("dynamicsPressureOpacity", 0.),
        ("plotSmoothing", 0.), ("shapeRoundness", 1.), ("shapeOrientation", 1.)];
    values.retain(|(name, _)| !fields.iter().any(|f| f.0 == *name));
    values.extend_from_slice(fields);
    let pack = procreate_brush_with_curves(values, curves, &[("Shape.png", &shape), ("Grain.png", &grain)]);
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

#[test]
fn depth_attenuates_above_the_minimum() {
    let half = [(0., 0.5), (1., 0.5)];
    let b = import(&[("grainDepth", 0.8), ("grainDepthMinimum", 0.2),
        ("textureDepthTilt", 1.), ("textureDepthTiltAngle", 1.)],
        &[("dynamicsPressureGrainDepthCurve", &half)]);
    let p = StrokePoint { tilt: [std::f32::consts::FRAC_PI_4, 0.], ..at(0.3) };
    let remaining = (0.5 - 0.19099) / 0.80901;
    near(down(&b, 1, p)[0].material[0], 0.2 + 0.6 * HALF_RESPONSE * remaining);
}

#[test]
fn depth_jitter_is_per_copy_and_graph_scaled() {
    let half = [(0., 0.5), (1., 0.5)];
    let b = import(&[("shapeCount", 1.), ("grainDepth", 0.8), ("grainDepthMinimum", 0.2),
        ("grainDepthJitter", 1.)], &[("dynamicsPressureGrainDepthJitterCurve", &half)]);
    let span = 0.6 * HALF_RESPONSE;
    let lower = 0.8 - span;
    let mut bins = [0usize; 4];
    for id in 1..=512 {
        let mut low = 1f32;
        let mut high = 0f32;
        for d in down(&b, id, at(0.6)) {
            let v = d.material[0];
            assert!(((lower - 0.0001)..0.8001).contains(&v), "{v}");
            low = low.min(v);
            high = high.max(v);
            bins[(((v - lower) / (span * 0.25)) as usize).min(3)] += 1;
        }
        assert!(high - low > 0.01);
    }
    assert!(bins.iter().all(|n| (1792..2304).contains(n)), "{bins:?}");
}

#[test]
fn motion_and_zoom_are_live_at_the_first_center() {
    let zero = [(0., 0.), (1., 0.)];
    let fields = [("textureMovement", 1.), ("textureZoom", 1.)];
    let first = |b: BrushSnapshot| down(&b, 4, at(0.4))[0];
    let reference = first(import(&fields, &[]));
    for graph in ["dynamicsPressureGrainMovementCurve", "dynamicsPressureGrainScaleCurve",
                  "dynamicsPressureGrainZoomCurve"] {
        let changed = first(import(&fields, &[(graph, &zero)]));
        assert_ne!(reference, changed, "{graph}");
    }
}

#[test]
fn motion_graph_matches_its_sampled_value() {
    let half = [(0., 0.5), (1., 0.5)];
    let raw = import(&[("textureMovement", f64::from(HALF_RESPONSE))], &[]);
    let graph = import(&[("textureMovement", 1.)], &[("dynamicsPressureGrainMovementCurve", &half)]);
    let stationary = import(&[], &[]);
    let first = |b| down(b, 17, at(0.4));
    assert_eq!(first(&raw), first(&graph));
    assert_ne!(first(&raw), first(&stationary));
}

#[test]
fn static_orientation_does_not_absorb_movement_rotation() {
    let b = import(&[("textureApplication", 1.), ("textureOrientation", 3.),
        ("textureRotation", -0.5), ("textureInverted", 1.)], &[]);
    let grain = b.grain.unwrap();
    assert!(!grain.invert);
    near(grain.rotation_radians.cos(), -1.);
    near(grain.rotation_radians.sin(), 0.);
}

#[test]
fn unknown_and_legacy_blend_numbers() {
    use layer_core::GrainBlendMode::*;
    let mode = |v| import(&[("grainBlendModeExtended", v)], &[]).grain.unwrap().mode;
    assert_eq!(import(&[], &[]).grain.unwrap().mode, Multiply);
    assert_eq!(mode(19.), mode(34.));
    assert_eq!(mode(27.), Height);
    assert_eq!(mode(28.), LinearHeight);
    let normal = mode(0.);
    assert_eq!(mode(30.), normal);
    assert_eq!(mode(31.), normal);
    assert_ne!(normal, Multiply);
    assert_ne!(mode(8.), mode(10.));
    assert_ne!(mode(4.), mode(6.));
    assert_ne!(mode(26.), Multiply);
}

#[test]
fn scale_reaches_ordered_grain() {
    let cases = [(0.0, 4.0), (0.01, 25.6), (0.05, 1024.0 * (0.05_f32 / 16.).sqrt()), (1.0, 256.0)];
    let scales = cases.map(|(v, expected)| {
        let brush = import(&[("textureScale", v), ("grainDepth", 1.)], &[]);
        let value = brush.grain.unwrap().scale;
        let (base, _) = layer_core::ordered_grain_base(value);
        eprintln!("textureScale {v}, stored {value}, base {base}, expected {expected}");
        (base, expected)
    });
    for (base, expected) in scales { near(base, expected); }
}
