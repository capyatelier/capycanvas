use super::procreate_strokes::*;

#[test]
fn pen_touch_and_deliberate_zero() {
    let pts = path(&[(0., 0), (64., 60_000), (128., 120_000)]);
    for (pen, start, amount) in [
        (None, 0.75, 0.75), (Some(0.), 0.75, 0.), (Some(0.25), 0., 0.25),
    ] {
        let mut fields = vec![("taperStartLength", 0.8), ("taperSize", start), ("taperVersion", 1.)];
        if let Some(s) = pen { fields.push(("pencilTaperSize", s)); }
        let b = brush(&fields);
        for (is_pen, tool, force, size) in [
            (true, StrokeTool::Brush, None, amount),
            (true, StrokeTool::Eraser, None, amount),
            (false, StrokeTool::Brush, Some(1.), start),
            (false, StrokeTool::Brush, None, start),
        ] {
            let ctx = OrderedStrokeContext {
                is_pen, pressure_enabled: is_pen || force.is_some(), finger_force: force, ..Default::default()
            };
            let d = replay(&stroke(&b, ctx, tool, &pts));
            near(d[0].radii[0], 32. * (1. - size as f32));
        }
    }
}

#[test]
fn classic_length_selected_by_touch_key_presence() {
    let p = path(&[(0., 0), (64., 100_000)]);
    for (extra, classic) in [(None, false), (Some(("taperEndLength", 0.)), true),
        (Some(("taperVersion", 0.499)), true), (Some(("taperVersion", 0.5)), false)] {
        let mut fields = vec![("pencilTaperEndLength", 0.75), ("pencilTaperSize", 0.5)];
        fields.extend(extra);
        let d = draw(&brush(&fields), &p);
        let x = d.last().unwrap().center.x - 64.5;
        let end = if classic { 64. * 1.66 } else { 64. };
        assert!((end - 11.0..=end + 0.001).contains(&x), "{fields:?} {x} vs {end}");
    }
}

#[test]
fn reversal_splits_and_cancel() {
    let p = reversal();
    let b = brush(&[("pencilTaperStartLength", 0.8), ("pencilTaperEndLength", 0.6),
        ("pencilTaperSize", 0.5), ("pencilTaperOpacity", 0.7), ("taperVersion", 1.)]);
    let (control, undo) = stream(&b, &p, 97, false, false, ToolKind::Pen);
    assert_eq!(undo, 1);
    assert!(!control.real.is_empty());
    for cadence in [1, 2, 7, 31, 64] {
        let (actual, undo) = stream(&b, &p, cadence, true, false, ToolKind::Pen);
        assert_eq!(undo, 1);
        assert!(actual.real == control.real, "split {cadence} lengths {} and {}", actual.real.len(), control.real.len());
    }
    let (_, undo) = stream(&b, &p, 11, true, true, ToolKind::Pen);
    assert_eq!(undo, 0);
}


fn exact(b: &BrushSnapshot, points: &[StrokePoint]) -> Vec<Dab> {
    replay(&stroke(b, OrderedStrokeContext { exact: true, ..Default::default() }, StrokeTool::Brush, points))
}

#[test]
fn saturation_damage_and_links() {
    let pts = path(&[(0., 0), (64., 80_000), (128., 100_000)]);
    for value in [-1., 0., 0.3, 1., 2., f64::NAN, f64::INFINITY] {
        let mut fields = vec![("taperStartLength", 1.), ("taperOpacity", 0.4),
            ("pencilTaperOpacity", value), ("taperVersion", 1.)];
        let d = exact(&brush(&fields), &pts);
        let a = if value.is_finite() { value.clamp(0., 1.) as f32 } else { 0.4 };
        near(alpha(&d[0]), 1. - a.powf(2.5));
        fields.extend([("pencilTaperSizeLinked", 1.), ("taperSizeLinked", 1.)]);
        assert_eq!(d, exact(&brush(&fields), &pts));
    }
}

fn check_transfer(pts: &[StrokePoint], start: f32, end: f32, tip: f32, dabs: &[Dab]) {
    let knots: Vec<_> = pts.iter().map(|p| p.position.x - pts[0].position.x).collect();
    let length = *knots.last().unwrap();
    let at = |x: f32| {
        let loss = |s, t: f32| if t == 0. { 1. } else {
            let u: f32 = s / t;
            1. - (0.8 * (1. - u.clamp(0., 1.).powf(1. - 0.984375 * tip))).powf(2.5)
        };
        loss(x, start) * loss(length - x, end)
    };
    assert!(dabs.len() >= 6);
    for d in dabs {
        let x = d.center.x - pts[0].position.x;
        let i = knots.partition_point(|k| *k <= x).saturating_sub(1).min(knots.len() - 2);
        let (l, r) = (knots[i], knots[i + 1]);
        let (b, c) = (at(l), at(r));
        let a = if i == 0 { 2. * b - c } else { at(knots[i - 1]) };
        let e = knots.get(i + 2).map_or(2. * c - b, |v| at(*v));
        let (s, k) = (std::f32::consts::FRAC_PI_2 * (x - l) / (r - l)).sin_cos();
        let expected = (a + b + c + e + s * (c - a) + k * (b - e)) * 0.25;
        near(alpha(d), expected.clamp(0., 1.));
        near(d.radii[0], 32.);
    }
}

#[test]
fn strict_clock_overlapping_arms_and_nonuniform_knots() {
    for (t, start, end) in [(83_339, 112., 96.), (83_340, 112., 144.), (83_341, 48., 144.)] {
        let p = path(&[(0., 0), (48., t), (112., 100_000), (144., 166_680)]);
        let neutral = exact(&brush(&[]), &p);
        for tip in [0., 0.7, 1.] {
            let b = brush(&[("pencilTaperStartLength", 1.), ("pencilTaperEndLength", 1.),
                ("pencilTaperShape", tip), ("pencilTaperOpacity", 0.8)]);
            let d = exact(&b, &p);
            assert!(d.iter().map(|d| d.center).eq(neutral.iter().map(|d| d.center)));
            check_transfer(&p, start, end, tip as f32, &d);
        }
    }
}

#[test]
fn equal_time_repair_and_terminal_dwell() {
    let p = path(&[(0., 0), (16., 0), (48., 0), (128., 0)]);
    let b = brush(&[("pencilTaperStartLength", 0.15), ("pencilTaperEndLength", 0.15),
        ("pencilTaperOpacity", 0.8)]);
    let d = exact(&b, &p);
    check_transfer(&p, 48., 112., 0., &d);
    let mut dwell = p;
    dwell.push(point(192.5, 64.5, 1., 520_000));
    let held = exact(&b, &dwell);
    assert_eq!(d.len(), held.len());
    for (a, b) in d.iter().zip(&held) { near(alpha(a), alpha(b)); }
}

#[test]
fn classic_extension_follows_the_final_raw_turn() {
    let b = brush(&[("taperVersion", 0.), ("taperEndLength", 1.), ("taperOpacity", 0.5),
        ("plotSpacing", 0.001)]);
    for is_pen in [false, true] {
        for sign in [-1., 1.] {
            let p = [point(64., 64., 1., 0), point(128., 64., 1., 40_000),
                point(128., 64. + 48. * sign, 1., 80_000)];
            let ctx = OrderedStrokeContext { is_pen, exact: true, ..Default::default() };
            let d = replay(&stroke(&b, ctx, StrokeTool::Brush, &p));
            let mut target = p[2].position;
            let mut h = 48.;
            let mut theta = std::f32::consts::FRAC_PI_2 * sign;
            let mut delta = theta;
            for _ in 0..if is_pen { 1 } else { 4 } {
                h *= 0.66;
                delta *= 1.125;
                theta += delta;
                target.x += h * theta.cos();
                target.y += h * theta.sin();
            }
            let last = d.last().unwrap().center;
            assert!((target.x - last.x).hypot(target.y - last.y) < 1.25, "{target:?} {last:?}");
        }
    }
}

#[test]
fn signed_pressure_at_start_and_unmeasured_tilt() {
    let p = [point(64., 64., 0.25, 0), point(192., 64., 0.25, 100_000)];
    for sign in [-0.6, 0.6] {
        for fade in [-1., 0., 0.4, 1., 2.] {
            let b = brush(&[("pencilTaperStartLength", 0.75), ("taperPressure", fade),
                ("dynamicsPressureSize", sign), ("dynamicsPressureOpacity", sign),
                ("dynamicsPressureShapeRoundnessMinimum", 0.5), ("dynamicsTiltSize", 0.75)]);
            let s = (1. - fade.clamp(0., 1.) as f32) * 0.25;
            let g = if sign < 0. { 1. - 0.6 * s } else { 0.4 + 0.6 * s };
            let ctx = OrderedStrokeContext { exact: true, tilt_measured: false, ..Default::default() };
            let hit = |points| replay(&stroke(&b, ctx, StrokeTool::Brush, points))[0];
            let d = hit(&p);
            near(d.radii[0], 32. * g);
            near(d.radii[1], d.radii[0] * (0.5 + 0.5 * s));
            near(alpha(&d), g.powf(2.5));
            assert_eq!(d.radii, hit(&p.map(|pt| StrokePoint { tilt: [1.45, 0.], ..pt })).radii);
        }
    }
}

#[test]
fn first_gap_residual_and_full_thinning_floor() {
    for size in [0., 0.5, 1.] {
        let b = brush(&[("pencilTaperStartLength", 1.), ("pencilTaperSize", size)]);
        let p = path(&[(0., 0), (0.125, 1_000), (0.5, 1_500), (42., 40_000), (128., 90_000)]);
        let d = exact(&b, &p);
        let width = 64. * (1. - size as f32);
        near(d[0].radii[0], (0.5 * width).max(0.01));
        near(d[1].center.x - d[0].center.x,
            (0.0083 + 0.1 * std::f32::consts::SQRT_2) * width * 262. / 256. + 0.6);
        assert!(d.windows(2).all(|ab| ab[1].center.x > ab[0].center.x));
    }
}

#[test]
fn phase_uses_unthinned_distance_and_retiles_at_output_width() {
    for (scale, a) in [(0.00001, 1. / 4096.), (0.25, 0.25)] {
        let tip = mask();
        let fields = source(&[("textureScale", scale), ("textureMovement", 0.75),
            ("textureZoom", 0.), ("textureOffsetJitter", 0.), ("pencilTaperStartLength", 1.), ("pencilTaperSize", 0.5),
            ("grainDepth", 0.7)]);
        let pack = super::procreate_brush_with_curves(fields, &[], &[("Shape.png", &tip), ("Grain.png", &tip)]);
        let b = pack.to_snapshot().unwrap();
        let g = b.grain.as_ref().unwrap();
        assert!(!g.offset_jitter);
        let p = path(&[(0., 0), (42., 50_000), (96., 100_000), (140., 145_000)]);
        let d = exact(&b, &p);
        let tile = |width: f32| (width * std::f32::consts::SQRT_2 * f32::max(a, 1./32.)).max(1.);
        near(d[0].radii[0], 16.);
        for hit in &d {
            let t = tile(2. * hit.radii[0]);
            for (v, c) in [(hit.previous[1], hit.center.x), (hit.previous[2], hit.center.y)] {
                near(v, 0.75 * c * t / tile(64.));
            }
            near(hit.material[0], 0.7);
            near(hit.previous_contact[3], (t / (256. * a.sqrt())).max(0.001));
        }
        assert_eq!(d, exact(&restored(&b), &p));
    }
}

#[test]
fn animation_switch_changes_only_the_revisable_tail() {
    let p = path(&(0..=28).map(|i| (10. * i as f32, i * 7_000)).collect::<Vec<_>>());
    let collect = |animation: Option<f64>| {
        let mut fields = vec![("pencilTaperEndLength", 1.), ("pencilTaperSize", 0.8)];
        if let Some(a) = animation { fields.push(("pencilTipAnimation", a)); }
        stream(&brush(&fields), &p, 1, false, false, ToolKind::Pen).0
    };
    let off = collect(Some(0.499));
    let on = collect(Some(0.5));
    let default = collect(None);
    assert_eq!(on.real, off.real);
    assert_eq!(on.cuts, default.cuts);
    assert_eq!(on.ends, 1);
    let middle = &on.cuts[14..24];
    assert!(middle.iter().any(|&(n, p, r)| n > 0 && p > 0 && r < 24.), "{middle:?}");
    assert!(off.cuts[14..24].iter().all(|&(_, _, r)| r >= 31.99));
    assert!(on.cuts.windows(2).take(24).all(|w| w[0].0 <= w[1].0));
    assert!(on.preview.is_empty());
}

#[test]
fn cuts_across_pruning_random_gap_and_group_ordinals() {
    let p: Vec<_> = (0..=550).map(|i| point(120. + 40. * (i as f32 * 0.05).sin(),
        118. + 37. * (i as f32 * 0.13).cos(), 0.65, i * 900)).collect();
    let b = brush(&[("pencilTaperStartLength", 1.), ("pencilTaperEndLength", 0.9),
        ("pencilTaperSize", 0.6), ("pencilTipAnimation", 0.), ("shapeCount", 0.12),
        ("plotSpacingJitter", 0.3), ("dynamicsJitterSize", 0.2), ("shapeRandomise", 1.)]);
    let (a, _) = stream(&b, &p, 113, false, false, ToolKind::Pen);
    let (c, _) = stream(&restored(&b), &p, 7, true, false, ToolKind::Pen);
    assert!(a.real.len() > 256);
    assert!(a.real == c.real, "lost ordinal at {:?}", a.real.iter().zip(&c.real).position(|(u,v)| u != v));
    assert_eq!((a.ends, c.ends), (1, 1));
    assert!(c.preview.is_empty());
}

#[test]
fn tap_is_single_and_dense_walk_includes_omitted_prefix() {
    let b = brush(&[("pencilTaperStartLength", 1.), ("pencilTaperEndLength", 1.),
        ("pencilTaperSize", 1.), ("pencilTaperOpacity", 1.)]);
    for p in [path(&[(0., 0)]), path(&[(0., 0), (0., 20_000), (0., 250_000)])] {
        let d = draw(&b, &p);
        assert_eq!(d.len(), 1);
        near(d[0].radii[0], 32.);
        near(alpha(&d[0]), 1.);
    }
    let dense = brush(&[("shapeCount", 1.), ("plotSpacing", 0.),
        ("pencilTaperEndLength", 0.8), ("pencilTaperSize", 0.75)]);
    assert_eq!(draw(&dense, &path(&[(0., 0), (16_000., 100_000), (32_000., 200_000)])).len(), 400_000);
}

#[test]
fn pressure_bounds_and_bleed_follow_the_same_fade() {
    let p = [point(64.5,64.5,0.8,0),point(180.5,64.5,0.8,100_000)];
    for sign in [0.7,-0.7] {
        let mut controls = vec![("pencilTaperStartLength",1.), ("minSize",0.0625),
            ("minOpacity",0.2), ("maxOpacity",0.8), ("dynamicsPressureSize",sign),
            ("dynamicsPressureOpacity",sign), ("dynamicsPressureBleed",0.6)];
        let full = exact(&brush(&controls),&p)[0];
        controls.push(("taperPressure",0.5));
        let half = exact(&brush(&controls),&p)[0];
        let factor = |p:f32| if sign > 0. { 0.3+0.7*p } else { 1.-0.7*p };
        near(half.radii[0], 8.+24.*factor(0.4));
        near(alpha(&half), (alpha(&full)*(factor(0.4)/factor(0.8)).powf(2.5)).min(1.));
        near(half.material[3],0.6);
        near(half.contact[3],0.4);
        near(half.contact[0],full.contact[0]);
    }
}

#[test]
fn scatter_contracts_by_geometric_reach_only() {
    let p = path(&[(0.,0),(80.,60_000),(128.,120_000)]);
    let mut fields = vec![("plotJitter",0.8), ("plotJitterLongitudinal",0.7),
        ("pencilTaperStartLength",1.), ("shapeCount",1.), ("shapeFlipXJitter",1.),
        ("shapeFlipYJitter",1.), ("dynamicsJitterHue",1.)];
    let plain = exact(&brush(&fields),&p);
    fields.push(("pencilTaperSize",0.75));
    let tapered = exact(&brush(&fields),&p);
    assert!(plain.len() >= 16 && tapered.len() >= 16);
    let reach = 1.+32.*std::f32::consts::SQRT_2;
    let scale = (1.+0.25*(reach-1.))/reach;
    assert!(plain[..16].iter().any(|d| (d.center.y-64.5).abs() > 0.1));
    for (a,b) in plain.iter().zip(&tapered).take(16) {
        near(b.radii[0],8.);
        near(b.center.x,64.5+(a.center.x-64.5)*scale);
        near(b.center.y,64.5+(a.center.y-64.5)*scale);
        assert_eq!(a.texture_sign,b.texture_sign);
        assert_eq!(a.color_rgba_linear,b.color_rgba_linear);
        assert_eq!(a.material,b.material);
        assert_eq!(a.contact,b.contact);
    }
}

#[test]
fn classic_start_and_zero_motion_last_chord() {
    let b = brush(&[("taperStartLength",0.25), ("taperEndLength",0.9), ("taperOpacity",0.8)]);
    let mut p = path(&[(0.,0),(32.,20_000),(73.,40_000),(192.,60_000)]);
    let last = p[3];
    p.push(StrokePoint { elapsed_micros:90_000, ..last });
    let d = exact(&b,&p);
    assert!(d.last().unwrap().center.x <= last.position.x);
    check_transfer(&p[..4],128.,0.,0.,&d);
}

#[test]
fn first_immutable_prefix_and_replay() {
    let p = path(&(0..=45).map(|i| ((i*7) as f32,i*5_000)).collect::<Vec<_>>());
    let b = brush(&[("pencilTaperStartLength",1.),("pencilTaperEndLength",0.75),
        ("pencilTaperOpacity",0.5),("pencilTaperSize",0.6),("pencilTipAnimation",1.)]);
    let (live,_) = stream(&b,&p,1,true,false,ToolKind::Pen);
    assert!(live.cuts.len()>=45);
    assert!(live.cuts[..16].iter().all(|c| c.0==0), "unresolved start should be provisional");
    assert!(live.cuts[28..42].iter().any(|&(n,k,_)| n>0 && k>0));
    let mut saved = stroke(&restored(&b),OrderedStrokeContext::default(),StrokeTool::Brush,&p);
    saved.id = live.stroke_id.unwrap();
    let regenerated = replay(&saved);
    assert_eq!(live.real.len(),regenerated.len());
    for (a,b) in live.real.iter().zip(&regenerated) {
        near(a.center.x,b.center.x);
        near(a.center.y,b.center.y);
        near(a.radii[0],b.radii[0]);
        near(alpha(a),alpha(b));
    }
}

#[test]
fn preserve_measured_growth_in_both_axes() {
    let mut p = path(&[(0.,0),(90.,50_000),(240.,100_000)]);
    for s in &mut p { s.tilt=[1.2,0.]; }
    let growth = 64. * (1.-(0.28648-0.19099)/0.80901);
    for size in [0.,0.75,1.] {
        let b = brush(&[("dynamicsTiltSize",0.25),("sizeTiltAngle",1.),("shapeRoundness",0.5),
            ("pencilTaperStartLength",1.), ("pencilTaperSize",size)]);
        let d = exact(&b,&p);
        let remaining = 1.-size as f32;
        near(d[0].radii[0],32.*remaining+growth*0.5);
        near(d[0].radii[1],16.*remaining+growth*0.5);
    }
}

#[test]
fn heading_before_a_vertical_move_from_rest() {
    let b = brush(&[("taperVersion", 0.), ("taperEndLength", 1.), ("taperOpacity", 0.5),
        ("plotSpacing", 0.001)]);
    let p = [point(120., 40., 1., 0), point(120., 40., 1., 40_000), point(120., 88., 1., 80_000)];
    let d = exact(&b, &p);
    let last = d.last().unwrap().center;
    let theta = std::f32::consts::FRAC_PI_2 * 2.125;
    let target = [120. + 48. * 0.66 * theta.cos(), 88. + 48. * 0.66 * theta.sin()];
    assert!((target[0] - last.x).hypot(target[1] - last.y) < 1.25, "{target:?} vs {last:?}");
}

#[test]
fn detached_motion_has_no_classic_extension() {
    let b = brush(&[("taperVersion", 0.), ("taperEndLength", 1.), ("plotFFTSmoothingAmount", 0.4),
        ("plotSpacing", 0.001)]);
    assert!(b.motion_kernels.0.as_ref().unwrap().for_pointer(true).radius > 0);
    let plain = brush(&[("taperVersion", 0.), ("plotFFTSmoothingAmount", 0.4), ("plotSpacing", 0.001)]);
    let mut p = path(&(0..=40).map(|i| (5. * i as f32, i * 4167)).collect::<Vec<_>>());
    p.last_mut().unwrap().position.x += 30.;
    let end = |b| replay(&stroke(b, OrderedStrokeContext {
        detached_motion: true, ..Default::default()
    }, StrokeTool::Brush, &p)).last().unwrap().center.x;
    near(end(&b), end(&plain));
}

#[test]
fn classic_walk_cannot_consult_future_knots() {
    let b = brush(&[("taperStartLength",0.125), ("taperSize",0.5), ("taperShape",0.75), ("plotSpacing",0.02)]);
    let d = exact(&b,&path(&[(0.,0),(64.,40_000),(128.,80_000)]));
    let step = |x: f32| (0.0083+0.02*std::f32::consts::SQRT_2) * (32.+32.*(x/64.).powf(1.-0.984375*0.75))*262./256. + 0.52;
    let first = step(0.);
    near(d[1].center.x - 64.5,first);
    let second = first + (first + step(first))*0.5;
    assert!(second < 4.);
    near(d[2].center.x - 64.5,second);
}

#[test]
fn start_only_retains_last_easing_interval() {
    let b = brush(&[("pencilTaperStartLength",0.1), ("pencilTaperSize",0.7), ("plotSpacing",0.02)]);
    let mut g = DabGenerator::new(RgbSpace::Srgb);
    g.reset_for_stroke_with_context(StrokeId(1),&b,OrderedStrokeContext { exact:true,..Default::default() });
    let mut d = Vec::new();
    for p in path(&[(0.,0),(32.,20_000),(64.,40_000),(96.,60_000)]) { g.append(p,&b,&mut d); }
    assert!(!d.is_empty());
    let last = d.last().unwrap().center.x - 64.5;
    assert!(last < 64., "committed through {last}, cutoff 64");
}

#[test]
fn animated_opacity_releases_to_eased_boundary() {
    let b = brush(&[("pencilTaperEndLength",0.1), ("pencilTaperOpacity",0.7), ("plotSpacing",0.02)]);
    let mut g = DabGenerator::new(RgbSpace::Srgb);
    g.reset_for_stroke_with_context(StrokeId(1),&b,OrderedStrokeContext { exact:true,..Default::default() });
    let mut d = Vec::new();
    for p in path(&[(0.,0),(32.,20_000),(64.,40_000),(96.,60_000)]) { g.append(p,&b,&mut d); }
    assert!(!d.is_empty(), "no committed prefix below E(96 - 32) = 32");
    let last = d.last().unwrap().center.x - 64.5;
    assert!((28. ..32.).contains(&last), "committed through {last}, cutoff 32");
}

#[test]
fn screen_oriented_grain_rotates_with_view() {
    use layer_engine::{CanvasEngine, ViewTransform, input_queue};
    let tip = mask();
    let fields = source(&[("oriented",1.),("textureScale",0.25),("textureMovement",0.75),
        ("textureZoom",0.),("textureOffsetJitter",0.), ("pencilTaperStartLength",1.), ("pencilTaperSize",0.5),
        ("grainDepth",0.7)]);
    let pack = super::procreate_brush_with_curves(fields,&[],&[("Shape.png",&tip),("Grain.png",&tip)]);
    let b = pack.to_snapshot().unwrap();
    assert!(b.options.as_ref().unwrap().oriented);
    let (mut input, consumer) = input_queue(64);
    let mut v = view();
    v.document_to_surface = [0.,1.,-1.,0.,256.,0.];
    let inverse = ViewTransform { surface_to_document:[0.,-1.,1.,0.,0.,256.], ..ViewTransform::IDENTITY };
    let mut e = CanvasEngine::new(Trace::default(),document(),consumer,v,inverse).unwrap();
    e.set_brush(b).unwrap();
    for (i,phase) in [PenPhase::Down,PenPhase::Move,PenPhase::Up].into_iter().enumerate() {
        let ev = event(i,point(224.5,96.5+64.*i as f32,1.,i as u32*60_000),phase,ToolKind::Pen);
        input.push(ev).unwrap();
    }
    e.render_frame_at(1_122_000_000).unwrap();
    let d = e.backend_mut().real[0];
    near(d.center.x,96.5);
    near(d.center.y,31.5);
    near(d.radii[0],16.);
    near(d.previous[1].abs(),0.75*0.5*d.center.y);
    near(d.previous[2].abs(),0.75*0.5*d.center.x);
}

#[test]
fn span_alone_holds_the_open_start() {
    let b = brush(&[("pencilTaperStartLength",1.), ("plotSpacing",0.02)]);
    let mut g = DabGenerator::new(RgbSpace::Srgb);
    g.reset_for_stroke_with_context(StrokeId(1),&b,OrderedStrokeContext { exact:true,..Default::default() });
    let mut d = Vec::new();
    for p in path(&[(0.,0),(32.,20_000),(64.,40_000),(96.,60_000)]) { g.append(p,&b,&mut d); }
    assert!(d.is_empty(), "committed {} during open start", d.len());
}

#[test]
fn analytic_growth_uses_the_independent_size_loss() {
    use layer_render::{DabStyle, ordered_analytic_radius, ordered_dab_geom};
    for size in [0.,0.5,0.9] {
        let b = super::procreate_brush(source(&[("pencilTaperStartLength",1.),
            ("pencilTaperSize",size), ("shapeRoundness",0.7)])).to_snapshot().unwrap();
        let style = DabStyle::for_brush(&b,StrokeTool::Brush);
        assert!(!style.tip.is_mask() && style.ordered_stamp);
        let hit = exact(&b,&path(&[(0.,0),(64.,40_000),(128.,100_000)]))[0];
        let expected = ordered_analytic_radius(hit.radii[0],1.-size as f32,hit.hardness,!style.rendering.anti_aliasing);
        near(ordered_dab_geom(&hit,&style,0).r,expected);
    }
}
