use super::procreate_brush_with_curves;
use layer_core::{BrushSnapshot, Point, StrokeId, StrokePoint};
use layer_engine::DabGenerator;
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

use layer_core::color::RgbSpace;

fn brush(color: [f32; 3], fields: &[Field], curves: &[Curve<'_>]) -> BrushSnapshot {
    let mut b = import(fields, curves);
    let [r, g, blue] = color.map(|v| RgbSpace::Srgb.decode(v.into()) as f32);
    b.color_rgba_linear = [r, g, blue, 1.];
    b.color_dynamics.secondary_color_rgba_linear = [0., 0., 1., 1.];
    b
}

fn rgb(hit: Dab) -> [f32; 3] {
    let [r, g, b, _] = hit.color_rgba_linear;
    [r, g, b].map(|v| RgbSpace::Srgb.encode(v.into()) as f32)
}

fn expect(hit: Dab, expected: [f32; 3]) {
    for (a, b) in rgb(hit).into_iter().zip(expected) {
        near(a, b);
    }
}

#[test]
fn identity_and_unused_barrel_terms() {
    let fields = [("dynamicsRollHue", 1.), ("dynamicsRollSaturation", 1.),
        ("dynamicsRollBrightness", 1.), ("dynamicsRollSecondaryColor", 1.)];
    let b = brush([0.9, 0.6, 0.2], &fields, &[]);
    let p = StrokePoint { twist: 1.2, ..at(0.7) };
    assert_eq!(down(&b, 1, p)[0].color_rgba_linear[..3], b.color_rgba_linear[..3]);
}

#[test]
fn absent_graph_means_full_signed_shift() {
    let b = brush([0.8, 0.4, 0.4], &[("dynamicsPressureHue", -1./3.),
        ("dynamicsPressureBrightness", -0.2), ("dynamicsPressureSaturation", 0.25)], &[]);
    for p in [0.1, 0.5, 1.] {
        expect(down(&b, 1, at(p))[0], [0.15, 0.15, 0.6]);
    }
}

#[test]
fn shifted_grey_and_graph_offsets() {
    let half = [(0., 0.5), (1., 0.5)];
    for (paint, shifted) in [([0.6, 0.600005, 0.6], [0.4; 3]), ([0.6, 0.45, 0.45], [0.1, 0.4, 0.1])] {
        let b = brush(paint, &[("dynamicsPressureHue", 2./3.),
            ("dynamicsPressureSaturation", 1.), ("dynamicsPressureBrightness", -0.4)],
            &[("dynamicsPressureHueCurve", &half), ("dynamicsPressureSaturationCurve", &half),
              ("dynamicsPressureBrightnessCurve", &half)]);
        expect(down(&b, 3, at(0.75))[0], shifted);
    }
}

#[test]
fn secondary_follows_tint() {
    let half = [(0., 0.5), (1., 0.5)];
    let b = brush([1., 0., 0.], &[("dynamicsPressureHue", 1./3.),
        ("dynamicsPressureSecondaryColor", 0.5)], &[("dynamicsPressureSecondaryColorCurve", &half)]);
    expect(down(&b, 4, at(0.8))[0], [0., 0.75, 0.25]);
}

#[test]
fn tilt_offsets_are_independent() {
    let b = brush([0.6, 0.3, 0.3], &[("dynamicsTiltAngle", 0.), ("hueTiltAngle", 0.),
        ("brightnessTiltAngle", 1.), ("saturationTiltAngle", 0.5), ("secondaryColorTiltAngle", 1.),
        ("dynamicsTiltHue", -0.5), ("dynamicsTiltSaturation", 0.35),
        ("dynamicsTiltBrightness", -0.4), ("dynamicsTiltSecondaryColor", 0.25)], &[]);
    let p = StrokePoint { tilt: [std::f32::consts::FRAC_PI_4, 0.], ..at(1.) };
    let wide = 1. - (0.5 - 0.19099) / 0.80901;
    let v = 0.6 - 0.4 * wide;
    let s = 0.5 + 0.35 * (1. - (0.5 - 0.19099) / 0.5);
    let t = 0.25 * wide;
    expect(down(&b, 5, p)[0], [v*(1.-t), v*(1.-s)*(1.-t),
        v*(1.-s*(1.-3./1024.))*(1.-t)+t]);
}

#[test]
fn independent_light_and_dark() {
    let fields = [("shapeCount", 1.), ("dynamicsJitterLightness", 0.6), ("dynamicsJitterDarkness", 0.4)];
    let [black, white, grey] = [0., 1., 0.4].map(|v| brush([v; 3], &fields, &[]));
    let mut bins = [[0usize; 2]; 2];
    for id in 1..=512 {
        let a = down(&black, id, at(1.));
        let b = down(&white, id, at(1.));
        let c = down(&grey, id, at(1.));
        assert_eq!([a.len(), b.len(), c.len()], [16; 3]);
        for i in 0..16 {
            let light = rgb(a[i])[0];
            let dark = 1. - rgb(b[i])[0];
            assert!((-0.0001..=0.6001).contains(&light) && (-0.0001..=0.4001).contains(&dark));
            expect(c[i], [0.4 * (1. - light - dark) + light; 3]);
            bins[usize::from(light > 0.3)][usize::from(dark > 0.2)] += 1;
        }
    }
    assert!(bins.iter().flatten().all(|n| (1792..2304).contains(n)), "{bins:?}");
}

#[test]
fn stroke_then_copy() {
    let b = brush([0.; 3], &[("shapeCount", 1.), ("dynamicsJitterStrokeDarkness", 1.),
        ("dynamicsJitterLightness", 1.)], &[]);
    let mut total = 0.;
    for id in 1..=512 {
        for d in down(&b, id, at(0.5)) {
            total += rgb(d)[0];
        }
    }
    let mean = total / 8192.;
    assert!((0.47..0.53).contains(&mean), "{mean}");
}

#[test]
fn hue_spans_one_quarter_turn_per_copy() {
    let b = brush([1., 0., 0.], &[("shapeCount", 1.), ("dynamicsJitterHue", 0.25)], &[]);
    let mut bins = [0usize; 4];
    for id in 1..=512 {
        let mut turns = [0f32; 16];
        for (i, hit) in down(&b, id, at(1.)).into_iter().enumerate() {
            let [r, g, blue] = rgb(hit);
            near(r, 1.);
            near(g.min(blue), 0.);
            turns[i] = (g - blue) / 6.;
            assert!(turns[i].abs() <= 0.12501);
            bins[(((turns[i] + 0.125) * 16.) as usize).min(3)] += 1;
        }
        assert!(turns.iter().any(|v| (*v - turns[0]).abs() > 0.001));
    }
    assert!(bins.iter().all(|n| (1792..2304).contains(n)), "{bins:?}");
}

#[test]
fn stroke_draw_is_constant_and_replayable() {
    let b = brush([1., 0., 0.], &[("shapeCount", 1.), ("dynamicsJitterStrokeHue", 0.25),
        ("jitterStrokeSecondary", 0.25)], &[]);
    let mut first = Vec::new();
    for id in 1..=32 {
        let a = down(&b, id, at(0.2));
        let c = down(&b, id, at(0.8));
        let reference = a[0].color_rgba_linear;
        assert!(a.iter().chain(&c).all(|d| d.color_rgba_linear == reference));
        first.push(reference);
    }
    assert!(first.windows(2).all(|p| p[0] != p[1]));
}

#[test]
fn saturation_draw_is_affine() {
    let b = brush([0.8, 0.6, 0.6], &[("shapeCount", 1.), ("dynamicsJitterSaturation", 0.5)], &[]);
    let mut sum = 0.;
    for id in 1..=512 {
        for hit in down(&b, id, at(0.5)) {
            let [r, g, blue] = rgb(hit);
            near(r, 0.8);
            near(g, blue);
            let s = 1. - g / r;
            assert!((0.1249..0.6251).contains(&s));
            sum += s;
        }
    }
    assert!((0.36..0.39).contains(&(sum / 8192.)), "{sum}");
}

#[test]
fn tilt_replaces_then_graph_adds_an_independent_draw() {
    let half = [(0., 0.5), (1., 0.5)];
    for (random, gate, angle, graph, color, channel) in [
        ("dynamicsJitterLightness", "lightnessJitterTilt", "lightnessJitterTiltAngle",
         "dynamicsPressureLightnessJitterCurve", [0.; 3], 0),
        ("jitterSecondary", "secondaryColorJitterTilt", "secondaryColorJitterTiltAngle",
         "dynamicsPressureSecondaryColorJitterCurve", [1., 0., 0.], 2),
    ] {
        let fields = [("shapeCount", 1.), (random, 0.8), (gate, 1.), (angle, 1.)];
        let b = brush(color, &fields, &[]);
        let c = brush(color, &fields, &[(graph, &half)]);
        let p = StrokePoint { tilt: [std::f32::consts::FRAC_PI_4, 0.], ..at(0.6) };
        let scale = 0.8 * (1. - (0.5 - 0.19099) / 0.80901);
        let mut sum = [0f32; 2];
        for id in 1..=512 {
            for d in down(&b, id, p) {
                let first = rgb(d)[channel];
                assert!(first <= scale + 0.0001);
                sum[0] += first;
            }
            for d in down(&c, id, p) {
                let both = rgb(d)[channel];
                assert!(both <= scale + 0.4001);
                sum[1] += (both - scale * 0.5 - 0.2).powi(2);
            }
        }
        assert!((sum[0] / 8192. - scale * 0.5).abs() < 0.012);
        let variance = sum[1] / 8192.;
        assert!((variance - (scale * scale + 0.16) / 12.).abs() < 0.004, "{variance}");
    }
}
