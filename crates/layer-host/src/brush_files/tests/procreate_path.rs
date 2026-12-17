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

fn step(raw: f32, stride:f32) -> f32 {
    (0.0083+std::f32::consts::SQRT_2*raw)*64.*262./256.*stride+0.5+raw
}

fn near(actual:f32, expected:f32) {
    assert!((actual-expected).abs()<0.002, "got {actual}, expected {expected}");
}

#[test]
fn residual_crosses_pieces_and_version_boundary() {
    for (version,stride) in [(1.,1.),(0.5,1.),(0.49,std::f32::consts::FRAC_1_SQRT_2)] {
        let b=import(&[("plotSpacingVersion",version)], &[]);
        let step=step(0.1,stride);
        let a=line(4,&b,&[(0.,0.),(80.,0.)]);
        let c=line(4,&b,&[(0.,0.),(7.,0.),(14.,0.),(52.,0.),(80.,0.)]);
        let expected=1+(80./step).floor() as usize;
        for d in [&a,&c] {
            assert_eq!(d.len(),expected);
            for (i,hit) in d.iter().enumerate() {
                near(hit.center.x,64.25+step*i as f32);
                near(hit.center.y,64.25);
            }
        }
    }
}

#[test]
fn first_turn_and_end_triple() {
    let b=import(&[("plotSpacing",0.),("shapeRotation",1.)], &[]);
    let hits=line(11,&b,&[(0.,0.),(8.,0.),(8.,8.)]);
    let s=step(0.,1.);
    let diagonal=26_f32.sqrt();
    let total=2.*(diagonal+10_f32.sqrt());
    assert_eq!(hits.len(), 1+(total/s).floor() as usize);
    near(hits[0].rotation[0],5./diagonal);
    near(hits[0].rotation[1],-1./diagonal);
    near(hits[1].center.x,64.25+5.*s/diagonal);
    near(hits[1].center.y,64.25-s/diagonal);
    let tail=total-(hits.len()-1) as f32*s;
    let last=hits.last().unwrap();
    near(last.center.x,72.25+tail/diagonal);
    near(last.center.y,72.25-5.*tail/diagonal);
}

#[test]
fn sub_four_pixel_corner() {
    let b=import(&[("plotSpacing",0.)], &[]);
    let hits=line(5,&b,&[(0.,0.),(2.,0.),(2.,2.)]);
    let s=step(0.,1.);
    assert!(hits.len()>=2);
    near(hits[1].center.x,64.25+3.*s/10_f32.sqrt());
    near(hits[1].center.y,64.25+s/10_f32.sqrt());
}

#[test]
fn gap_uses_interpolated_speed_and_carries_its_index() {
    let b=import(&[("plotSpacingSpeed",1.)], &[]);
    let s=step(0.1,1.);
    let hits=line(4,&b,&[(0.,0.),(80.,0.)]);
    near(hits[1].center.x,64.25+s);
    near(hits[2].center.x,64.25+s+s*(1.+s/80.));
}

#[test]
fn only_one_tap_at_rest() {
    let b=import(&[("shapeCount",1.)], &[]);
    let hits=line(2,&b,&[(0.,0.),(0.,0.),(0.,0.)]);
    assert_eq!(hits.len(),1);
}

#[test]
fn first_gap_is_uniform_and_reuses_the_pending_draw() {
    let b=import(&[("plotSpacingJitter",1.)], &[]);
    let mut histogram=[0;4];
    for id in 1..=2048 {
        let a=line(id,&b,&[(0.,0.),(32.,0.)]);
        let c=line(id,&b,&[(0.,0.),(7.,0.),(32.,0.)]);
        let u=(a[1].center.x-64.25)/step(0.1,1.)-1.;
        assert!((-0.0001..=1.0001).contains(&u),"{u}");
        histogram[((4.*u) as usize).min(3)]+=1;
        near(c[1].center.x,a[1].center.x);
    }
    assert!(histogram.iter().all(|n|(390..634).contains(n)),"{histogram:?}");
}

#[test]
fn coupled_radial_scatter() {
    let b=import(&[("plotJitter",0.5),("plotJitterLongitudinal",0.5)], &[]);
    let reach=(32.*std::f32::consts::SQRT_2+1.)*0.5;
    let mut histogram=[0;4];
    for id in 1..=2048 {
        let d=line(id,&b,&[(0.,0.),(32.,0.)]);
        let p=d[0].center;
        let r=(p.x-64.25).hypot(p.y-64.25)/reach;
        assert!(r<=1.0001,"{r}");
        histogram[((4.*r) as usize).min(3)] += 1;
    }
    assert!(histogram.iter().all(|n|(390..634).contains(n)),"{histogram:?}");
}

#[test]
fn dense_group_limit() {
    let b=import(&[("shapeCount",1.), ("plotSpacing",0.)], &[]);
    let d=line(2,&b,&[(0.,0.),(32000.,0.)]);
    assert_eq!(d.len(),400_000);
}

fn swept_tilt(fields:&[Field], lean:[f32;2]) -> Vec<Dab> {
    let brush=import(fields,&[]);
    let points:Vec<_>=[(0.,0.,0),(80.,0.8,8000)].into_iter().map(|(x,twist,elapsed_micros)|StrokePoint{
        position:Point{x:64.25+x,y:64.25},pressure:1.,tilt:lean,twist,elapsed_micros
    }).collect();
    let mut s=Stroke::new(StrokeId(17),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush,points).unwrap();
    s.barrel_twist=true;
    s.pen_up=true;
    let mut d=Vec::new();
    DabGenerator::generate(&s,RgbSpace::Srgb,&mut d);
    d
}

#[test]
fn newest_roll_at_first_interpolated_crossing() {
    let d=swept_tilt(&[("shapeRoll",1.),("shapeRollMode",1.)],[0.,0.25]);
    near(d[0].rotation[0],1.);
    near(d[1].rotation[0],0.8f32.cos());
    near(d[1].rotation[1],0.8f32.sin());
}

#[test]
fn compression_uses_the_whole_chord_direction() {
    let fields=[("sizeTiltAngle",1.),("dynamicsTiltSize",0.25),("dynamicsTiltCompression",1.)];
    let parallel=swept_tilt(&fields,[0.,1.2]);
    let across=swept_tilt(&fields,[1.2,0.]);
    near(parallel[1].radii[0],32.);
    let reach=1.-(0.28648-0.19099)/0.80901;
    near(across[1].radii[0],32.+32.*reach);
}
