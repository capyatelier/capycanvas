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

#[test]
fn nominal_bitmap() {
    let brush = import(&[], &[]);
    near(brush.diameter, 64.);
    let hit = down(&brush, 1, at(1.))[0];
    near(hit.radii[0], 32.);
    near(hit.radii[1], 32.);
    assert_eq!(hit.texture_sign,[1.,1.]);
    assert_eq!(hit.previous[3], 0.);
}

#[test]
fn count_transfer() {
    let half = [(0., 0.5), (1., 0.5)];
    for (value, expected) in [(0.,1), (0.19,2), (0.9,7), (1.,8)] {
        let b = import(&[("shapeCount", value)], &[("dynamicsPressureStampCountCurve", &half)]);
        assert_eq!(down(&b, 7, at(0.6)).len(), expected, "{value}");
    }
}

#[test]
fn count_jitter_masses() {
    let b = import(&[("shapeCount", 1.), ("shapeCountJitter", 1.)], &[]);
    let mut bins = [0usize;16];
    for id in 1..=8192 {
        let n = down(&b, id, at(1.)).len();
        bins[n-1] += 1;
    }
    assert!(bins[15] <= 1 && bins[..15].iter().all(|&n| (401..692).contains(&n)), "{bins:?}");
}

#[test]
fn pressure_floor_inside_aspect() {
    let b = import(&[("minSize", 0.0625), ("shapeRoundness", 0.5),
        ("dynamicsPressureShapeRoundnessMinimum", 0.2)], &[]);
    let hit = down(&b, 5, at(0.25))[0];
    near(hit.radii[0],32.);
    near(hit.radii[1],(16.+48.*0.5*(1.-0.8*0.75))*0.5);
}

fn reach(lean: f32, angle: f32) -> f32 {
    let flat = (1. - lean / std::f32::consts::FRAC_PI_2).clamp(0.,1.).max(0.28648);
    (1. - (flat - 0.19099)/(0.19099+0.61802*angle)).clamp(1./1024., 1.)
}

#[test]
fn tilt_domains() {
    let b = import(&[("shapeCount",1.), ("shapeCountTilt",1.), ("shapeCountTiltAngle",1.),
        ("dynamicsTiltSize",0.25), ("sizeTiltAngle",0.), ("dynamicsTiltAngle",0.3),
        ("dynamicsTiltShapeRoundnessMinimum",0.2), ("shapeRoundnessTiltAngle",0.5)], &[]);
    let p = StrokePoint { tilt: [0., 1.2], ..at(1.) };
    let d = down(&b, 5, p);
    let radius = (64. + 0.25*reach(1.2,0.)*256.)*0.5;
    assert_eq!(d.len(), 1+(15.*reach(1.2,1.)).floor() as usize);
    near(d[0].radii[0], radius);
    near(d[0].radii[1], radius*(1.-0.8*reach(1.2,0.5)));
    near(d[0].center.x, 96.+radius*reach(1.2,0.3)*std::f32::consts::FRAC_1_SQRT_2);
    near(d[0].center.y, 96.);
}

#[test]
fn angle_composition() {
    for (mode,roll) in [(0.,0.6), (1.,0.), (2.,0.)] {
        let b = import(&[("shapeRoll",1.),("shapeRollMode",mode),("shapeRotation",-0.7),
            ("shapeAngle",0.3),("shapeOrientation",3.)], &[]);
        let p = StrokePoint { tilt: [0.2, 0.], twist: 0.6, ..at(1.) };
        let hit = down(&b, 7, p)[0];
        let angle: f32 = 0.3+roll;
        near(hit.rotation[0], angle.cos());
        near(hit.rotation[1], angle.sin());
    }
}

#[test]
fn signed_follow_at_rest() {
    let b = import(&[("shapeRotation",-0.25),("shapeAngle",0.2)], &[]);
    let hit = down(&b,2,at(1.))[0];
    let angle = 0.2+0.25*0.75*std::f32::consts::FRAC_PI_4;
    near(hit.rotation[0],angle.cos());
    near(hit.rotation[1],angle.sin());
}

#[test]
fn squeeze_distribution() {
    let b = import(&[("shapeCount",1.),("jitterShapeRoundness",0.5),("jitterShapeRoundnessX",0.5)],&[]);
    let mut horizontal = 0;
    let mut unchanged = 0;
    for id in 1..=256 {
        for d in down(&b,id,at(1.)) {
            let [x,y] = d.radii;
            near(x.max(y),32.);
            assert!(x.min(y)>=15.999);
            horizontal += usize::from(x<y);
            unchanged += usize::from((x-y).abs()<0.0001);
        }
    }
    assert!((1820..2276).contains(&horizontal) && unchanged<4, "x smaller {horizontal}, equal {unchanged}");
}

#[test]
fn size_is_one_sided_per_copy() {
    let b = import(&[("shapeCount",1.),("dynamicsJitterSize",0.5)], &[]);
    let mut sum = 0.;
    for id in 1..=256 {
        let copies = down(&b,id,at(1.));
        assert_eq!(copies.len(),16);
        assert_ne!(copies[0].radii,copies[1].radii);
        for d in copies {
            assert!((15.999..=32.001).contains(&d.radii[0]), "{:?}",d.radii);
            sum+=d.radii[0];
        }
    }
    assert!((23.5..24.5).contains(&(sum/4096.)));
}

#[test]
fn zero_graphs_remove_copy_variation() {
    let zero = [(0.,0.),(1.,0.)];
    let curves: Vec<Curve<'_>> = ["dynamicsPressureStampCountJitterCurve","dynamicsPressureSizeJitterCurve",
        "dynamicsPressureShapeScatterCurve","dynamicsPressureShapeRoundessVerticalJitterCurve",
        "dynamicsPressureShapeRoundessHorizontalJitterCurve"].into_iter().map(|k|(k,zero.as_slice())).collect();
    let b = import(&[("shapeCount",1.),("shapeCountJitter",1.),("shapeScatter",2.),
        ("dynamicsJitterSize",1.),("jitterShapeRoundness",1.),("jitterShapeRoundnessX",1.)],&curves);
    let d = down(&b,58,at(1.));
    assert_eq!(d.len(),16);
    for hit in d {
        near(hit.radii[0],32.);
        near(hit.radii[1],32.);
        near(hit.rotation[0],1.);
        near(hit.rotation[1],0.);
    }
}

#[test]
fn randomized_angles_and_independent_flips() {
    let b = import(&[("shapeCount",1.),("shapeRandomise",1.),("shapeFlipXJitter",1.),("shapeFlipYJitter",1.)],&[]);
    let mut signs=[0;4];
    let mut quadrant=[0;4];
    for id in 1..=512 {
        let hits=down(&b,id,at(1.));
        assert_eq!(hits,down(&b,id,at(1.)));
        let [x,y]=hits[0].rotation;
        quadrant[2*usize::from(x<0.)+usize::from(y<0.)]+=1;
        for hit in hits {
            assert_eq!(hit.rotation,[x,y]);
            let [a,b]=hit.texture_sign;
            signs[2*usize::from(a<0.)+usize::from(b<0.)]+=1;
        }
    }
    assert!(signs.iter().all(|n|(1810..2286).contains(n)), "{signs:?}");
    assert!(quadrant.iter().all(|n|(78..179).contains(n)), "{quadrant:?}");
}

#[test]
fn angular_spread_uses_the_copy_curve() {
    let half=[(0.,0.5),(1.,0.5)];
    let b=import(&[("shapeCount",1.),("shapeScatter",0.5)],&[("dynamicsPressureShapeScatterCurve",&half)]);
    let mut sides=[0;4];
    for i in 1..=256 {
        for hit in down(&b,i,at(1.)) {
            let a=hit.rotation[1].atan2(hit.rotation[0])/std::f32::consts::FRAC_PI_4;
            assert!(a.abs()<=1024.0/1023.0+0.00001,"{a}");
            sides[((2.*(a+1.)) as usize).min(3)] += 1;
        }
    }
    assert!(sides.iter().all(|n|(841..1207).contains(n)), "{sides:?}");
}

#[test]
fn aspect_floor_and_absent_roll_terms() {
    let b=import(&[("shapeRoundness",0.), ("dynamicsRollSize",1.), ("dynamicsRollOpacity",1.)],&[]);
    let a=down(&b,1,at(1.))[0];
    let c=down(&b,1,StrokePoint {twist: 1.3,..at(1.)})[0];
    near(a.radii[1]/a.radii[0],0.05);
    assert_eq!(a.radii,c.radii);
    assert_eq!(a.flow,c.flow);
}

#[test]
fn count_tilt_on_an_upright_pen() {
    let b=import(&[("shapeCount",1.), ("shapeCountTilt",1.), ("shapeCountTiltAngle",1.)],&[]);
    assert_eq!(down(&b,9,at(1.)).len(),1);
}
