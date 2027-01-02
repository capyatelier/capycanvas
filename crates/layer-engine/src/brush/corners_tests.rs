use super::corners::is_corner_dab;
use super::*;
use layer_core::{BrushTaper, DefaultBrushPreset, Stroke, StrokeId, StrokeTool, TaperMode};

fn solid_ink(sharpness: f32, taper: TaperMode) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
    brush.diameter = 20.0;
    brush.stabilization.strength = 0.0;
    brush.corner_sharpness = sharpness;
    brush.taper = BrushTaper { mode: taper, ..BrushTaper::default() };
    brush
}

fn generate_dabs_with_id(id: StrokeId, brush: &BrushSnapshot, points: &[StrokePoint]) -> Vec<Dab> {
    let stroke = Stroke::new(
        id,
        layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
        StrokeTool::Brush,
        brush.clone(),
        points.to_vec(),
    )
    .unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

fn generate_dabs(brush: &BrushSnapshot, points: &[StrokePoint]) -> Vec<Dab> {
    generate_dabs_with_id(StrokeId(7), brush, points)
}

fn corner_points(interior_deg: f32, fillet_px: f32, leg: f32, step: f32, pressure: impl Fn(f32) -> f32) -> Vec<StrokePoint> {
    let half = (interior_deg * 0.5).to_radians();
    let d_in = [half.cos(), -half.sin()];
    let d_out = [-half.cos(), -half.sin()];
    let vertex = [200.0f32, 200.0f32];
    let mut raw: Vec<[f32; 2]> = Vec::new();
    let trim = if fillet_px > 0.0 { fillet_px / half.tan() } else { 0.0 };
    let n_in = ((leg - trim) / step).ceil().max(1.0) as usize;
    for i in 0..=n_in {
        let s = leg - (leg - trim) * (i as f32 / n_in as f32);
        raw.push([vertex[0] - d_in[0] * s, vertex[1] - d_in[1] * s]);
    }
    if fillet_px > 0.0 {
        let center = [vertex[0] - fillet_px / half.sin(), vertex[1]];
        let a0 = std::f32::consts::FRAC_PI_2 - half;
        let a1 = -a0;
        let steps = ((fillet_px * (a0 - a1)) / (step * 0.5)).ceil().max(4.0) as usize;
        for i in 1..steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            raw.push([center[0] + fillet_px * a.cos(), center[1] + fillet_px * a.sin()]);
        }
    }
    let n_out = ((leg - trim) / step).ceil().max(1.0) as usize;
    for i in 0..=n_out {
        if fillet_px == 0.0 && i == 0 { continue; }
        let s = trim + (leg - trim) * (i as f32 / n_out as f32);
        raw.push([vertex[0] + d_out[0] * s, vertex[1] + d_out[1] * s]);
    }
    let total = (raw.len().saturating_sub(1)).max(1) as f32;
    raw.into_iter().enumerate().map(|(i, [x, y])| {
        crate::test_support::point(x, y, pressure(i as f32 / total), i as u32 * 4_000)
    }).collect()
}

fn corner_groups(dabs: &[Dab]) -> Vec<Vec<Dab>> {
    let mut groups: Vec<Vec<Dab>> = Vec::new();
    for &dab in dabs {
        if !is_corner_dab(&dab) { continue; }
        if groups.last().and_then(|g| g.first()).is_some_and(|first| first.contact[2] == dab.contact[2]) {
            groups.last_mut().unwrap().push(dab);
        } else {
            groups.push(vec![dab]);
        }
    }
    groups
}

fn tip_reach(group: &[Dab], vertex: [f32; 2]) -> f32 {
    group.iter().map(|d| (d.center.x - vertex[0]).hypot(d.center.y - vertex[1]) + d.radii[0] * (0.5 + 0.5 * d.hardness)).fold(0.0f32, f32::max)
}

#[test]
fn zero_sharpness_has_no_state_and_matches_old_dabs_while_slider_shrinks_smoothly() {
    let pts = corner_points(60.0, 0.0, 120.0, 2.0, |_| 1.0);
    for taper in [TaperMode::Off, TaperMode::Auto, TaperMode::Fixed, TaperMode::Proportional] {
        let brush = solid_ink(0.0, taper);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(1), &brush);
        assert!(generator.corners.is_none());
        let dabs = generate_dabs(&brush, &pts);
        assert!(corner_groups(&dabs).is_empty());
    }
    let brush0 = solid_ink(0.0, TaperMode::Off);
    let base = generate_dabs(&brush0, &pts);
    let vertex = [200.0, 200.0];
    let r = brush0.diameter * 0.5;
    let mut prev_reach = f32::INFINITY;
    for slider in [1.0, 0.5, 0.2, 0.05, 0.01, 0.0] {
        let dabs = generate_dabs(&solid_ink(slider, TaperMode::Off), &pts);
        if slider == 0.0 {
            assert_eq!(dabs, base);
        } else {
            let groups = corner_groups(&dabs);
            assert_eq!(groups.len(), 1, "slider={slider}");
            let reach = tip_reach(&groups[0], vertex);
            assert!(reach < prev_reach, "slider={slider} reach={reach} prev={prev_reach}");
            prev_reach = reach;
        }
    }
    assert!(prev_reach - r < 0.05 * r, "near zero slider reach={prev_reach} vs r={r}");
}

#[test]
fn shape_reaches_outer_intersection_halfway_cap_and_stays_tangent_under_changing_pressure() {
    let vertex = [200.0, 200.0];
    let pts60 = corner_points(60.0, 0.0, 120.0, 1.5, |_| 1.0);
    let pts20 = corner_points(20.0, 0.0, 160.0, 1.5, |_| 1.0);
    for hardness in [1.0f32, 0.8, 0.5] {
        let r = 10.0 * (0.5 + 0.5 * hardness);
        let pen = |sharpness| BrushSnapshot { hardness, ..solid_ink(sharpness, TaperMode::Off) };
        let full = corner_groups(&generate_dabs(&pen(1.0), &pts60));
        assert_eq!(full.len(), 1, "h={hardness}");
        let reach100 = tip_reach(&full[0], vertex);
        assert!((reach100 - 2.0 * r).abs() <= 0.02 * r, "h={hardness} 60 deg @ 100%: reach={reach100}");

        let half = corner_groups(&generate_dabs(&pen(0.5), &pts60));
        assert_eq!(half.len(), 1, "h={hardness}");
        let reach50 = tip_reach(&half[0], vertex);
        assert!((reach50 - 1.5 * r).abs() <= 0.02 * r, "h={hardness} 60 deg @ 50%: reach={reach50}");

        let cap = corner_groups(&generate_dabs(&pen(1.0), &pts20));
        assert_eq!(cap.len(), 1, "h={hardness}");
        let reach20 = tip_reach(&cap[0], vertex);
        assert!((reach20 - 4.0 * r).abs() <= 0.02 * r, "h={hardness} 20 deg @ 100%: reach={reach20}");

        for falling in [true, false] {
            let pts = corner_points(60.0, 0.0, 140.0, 1.5, |t| if falling { 1.0 - 0.55 * t } else { 0.45 + 0.55 * t });
            let dabs = generate_dabs(&pen(1.0), &pts);
            let groups = corner_groups(&dabs);
            assert_eq!(groups.len(), 1, "h={hardness} falling={falling}");
            let body: Vec<Dab> = dabs.iter().copied().filter(|d| !is_corner_dab(d)).collect();
            let vi = body.iter().enumerate()
                .min_by(|(_, a), (_, b)| a.center.distance(Point { x: vertex[0], y: vertex[1] })
                    .total_cmp(&b.center.distance(Point { x: vertex[0], y: vertex[1] }))).unwrap().0;
            let vis_r = |d: Dab| f64::from(d.radii[0]) * (0.5 + 0.5 * f64::from(d.hardness));
            let line_from = |a: Dab, b: Dab, outward: [f64; 2]| -> ([f64; 2], f64) {
                let run = [f64::from(b.center.x - a.center.x), f64::from(b.center.y - a.center.y)];
                let len = run[0].hypot(run[1]);
                let u = [run[0] / len, run[1] / len];
                let s = [-u[1], u[0]];
                let side = if s[0] * outward[0] + s[1] * outward[1] < 0.0 { [-s[0], -s[1]] } else { s };
                let slope = (vis_r(a) - vis_r(b)) / len;
                let rise = (1.0 - slope * slope).sqrt();
                let n = [u[0] * slope + side[0] * rise, u[1] * slope + side[1] * rise];
                let offset = n[0] * f64::from(b.center.x) + n[1] * f64::from(b.center.y) + vis_r(b);
                (n, offset)
            };
            let (n_in, off_in) = line_from(body[vi - 10], body[vi - 3], [1.0, 0.0]);
            let (n_out, off_out) = line_from(body[vi + 3], body[vi + 10], [1.0, 0.0]);
            let vr = vis_r(body[vi]);
            let tip = *groups[0].last().unwrap();
            for (n, off) in [(n_in, off_in), (n_out, off_out)] {
                for d in &groups[0] {
                    let err = n[0] * f64::from(d.center.x) + n[1] * f64::from(d.center.y) + vis_r(*d) - off;
                    assert!(err <= 0.05 * vr, "h={hardness} falling={falling} overhang={err} vr={vr}");
                }
                let tip_gap = (off - (n[0] * f64::from(tip.center.x) + n[1] * f64::from(tip.center.y) + vis_r(tip))).abs();
                assert!(tip_gap <= 0.06 * vr, "h={hardness} falling={falling} tip_gap={tip_gap} vr={vr}");
            }
        }
    }
}

#[test]
fn detection_accepts_rounded_corners_and_rejects_curves_rest_and_tremble() {
    let brush = solid_ink(1.0, TaperMode::Off);
    for deg in [40.0, 60.0, 90.0, 120.0, 150.0] {
        for fillet in [0.0, 1.5, 3.0] {
            let pts = corner_points(deg, fillet, 120.0, 1.5, |_| 1.0);
            let groups = corner_groups(&generate_dabs(&brush, &pts));
            assert_eq!(groups.len(), 1, "deg={deg} fillet={fillet} groups={}", groups.len());
        }
    }
    let r = brush.diameter * 0.5;
    for mult in [3.0, 6.0, 12.0, 25.0, 40.0] {
        let cr = mult * r;
        let circle: Vec<_> = (0..=180).map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 180.0;
            crate::test_support::point(500.0 + cr * a.cos(), 500.0 + cr * a.sin(), 1.0, i * 4_000)
        }).collect();
        assert!(corner_groups(&generate_dabs(&brush, &circle)).is_empty(), "circle {mult}R");

        let s_curve: Vec<_> = (0..=180).map(|i| {
            let t = std::f32::consts::TAU * i as f32 / 180.0;
            crate::test_support::point(100.0 + cr * t, 500.0 + cr * t.sin(), 1.0, i * 4_000)
        }).collect();
        assert!(corner_groups(&generate_dabs(&brush, &s_curve)).is_empty(), "S-curve {mult}R");

        let ellipse: Vec<_> = (0..=180).map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 180.0;
            crate::test_support::point(500.0 + 1.5 * cr * a.cos(), 500.0 + cr * a.sin(), 1.0, i * 4_000)
        }).collect();
        assert!(corner_groups(&generate_dabs(&brush, &ellipse)).is_empty(), "ellipse {mult}R");
    }
    let rest: Vec<_> = (0..40).map(|i| {
        let x = if i < 20 { 50.0 + i as f32 * 3.0 } else { 107.0 };
        crate::test_support::point(x, 100.0, 1.0, i * 4_000)
    }).collect();
    assert!(corner_groups(&generate_dabs(&brush, &rest)).is_empty());

    let tremble: Vec<_> = (0..80).map(|i| {
        let y = 100.0 + if i % 2 == 0 { 0.5 } else { -0.5 };
        crate::test_support::point(50.0 + i as f32 * 2.5, y, 1.0, i * 4_000)
    }).collect();
    assert!(corner_groups(&generate_dabs(&brush, &tremble)).is_empty());
}

#[test]
fn held_stroke_replay_matches_live_cuts_and_end_taper_thins_corner_point() {
    let pts = corner_points(60.0, 0.0, 120.0, 2.0, |_| 1.0);
    let ctx = layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0);
    for mode in [TaperMode::Fixed, TaperMode::Proportional, TaperMode::Auto] {
        let brush = solid_ink(1.0, mode);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke_with_context(StrokeId(41), &brush, ctx);
        generator.begin_taper(&brush);
        let (mut held, mut live_slices, mut fed) = (HeldStroke::default(), Vec::<Vec<Dab>>::new(), Vec::new());
        let count = pts.len() as u32;
        for (index, &point) in pts.iter().enumerate() {
            let end = index as u32 + 1;
            if end == count { generator.append_end(point, &brush, &mut fed); }
            else { generator.append_committed(point, &brush, &mut fed); }
            held.stage(&mut generator, fed.drain(..), end);
            if end.is_multiple_of(8) && end < count {
                held.seal();
                held.release(&generator, &brush, Release::Settled, |slice| live_slices.push(slice.to_vec()));
            }
        }
        generator.finish(&brush, &mut fed);
        held.stage(&mut generator, fed.drain(..), count);
        held.seal();
        held.release(&generator, &brush, Release::All, |slice| live_slices.push(slice.to_vec()));

        let mut replay = DabGenerator::new(RgbSpace::Srgb);
        replay.reset_for_stroke_with_context(StrokeId(41), &brush, ctx);
        replay.begin_taper(&brush);
        let mut replay_slices = Vec::<Vec<Dab>>::new();
        crate::live_edit::stage_tapered_stroke(&pts, held.cuts(), &[], &[], true, &brush, &mut replay, None)
            .unwrap()
            .release(&replay, &brush, Release::All, |slice| replay_slices.push(slice.to_vec()));
        let split_slices = |slices: &[Vec<Dab>]| -> Vec<(Vec<Dab>, Vec<Dab>)> {
            slices.iter().map(|s| s.iter().copied().partition(is_corner_dab)).collect()
        };
        assert_eq!(split_slices(&live_slices), split_slices(&replay_slices), "mode={mode:?}");

        let live_flat: Vec<Dab> = live_slices.into_iter().flatten().collect();
        let generated = generate_dabs_with_id(StrokeId(41), &brush, &pts);
        let (live_corners, live_body): (Vec<Dab>, Vec<Dab>) = live_flat.iter().copied().partition(is_corner_dab);
        let (gen_corners, gen_body): (Vec<Dab>, Vec<Dab>) = generated.iter().copied().partition(is_corner_dab);
        assert_eq!(live_body, gen_body, "live vs generate body mode={mode:?}");
        assert_eq!(live_corners, gen_corners, "live vs generate corners mode={mode:?}");
        assert_eq!(corner_groups(&live_flat).len(), 1, "mode={mode:?}");
    }

    let short_tail = corner_points(60.0, 0.0, 120.0, 2.0, |_| 1.0);
    let vertex = [200.0, 200.0];
    let trim_idx = short_tail.iter().enumerate()
        .min_by(|(_, a), (_, b)| a.position.distance(Point { x: vertex[0], y: vertex[1] })
            .total_cmp(&b.position.distance(Point { x: vertex[0], y: vertex[1] }))).unwrap().0;
    let end_near_corner: Vec<_> = short_tail[..=(trim_idx + 12).min(short_tail.len() - 1)].to_vec();
    let mut tapered = solid_ink(1.0, TaperMode::Fixed);
    tapered.taper.fixed_widths = [0.0, 5.0];
    let plain_dabs = generate_dabs(&solid_ink(1.0, TaperMode::Off), &end_near_corner);
    let tapered_dabs = generate_dabs(&tapered, &end_near_corner);
    let plain_c = corner_groups(&plain_dabs);
    let tapered_c = corner_groups(&tapered_dabs);
    assert_eq!((plain_c.len(), tapered_c.len()), (1, 1));
    assert!(tip_reach(&tapered_c[0], vertex) < tip_reach(&plain_c[0], vertex) * 0.8);
    assert!(tapered_c[0][0].radii[0] < plain_c[0][0].radii[0] * 0.8);
}

#[test]
fn landing_preview_keeps_corner_dabs_unlinked() {
    let pts = corner_points(60.0, 0.0, 120.0, 2.0, |_| 1.0);
    let brush = solid_ink(1.0, TaperMode::Fixed);
    let full = generate_dabs(&brush, &pts);
    let preview = landing_preview(&brush, &full, 1.0);
    let orig_corners: Vec<Dab> = full.iter().copied().filter(is_corner_dab).collect();
    let prev_corners: Vec<Dab> = preview.iter().copied().filter(is_corner_dab).collect();
    assert!(!orig_corners.is_empty());
    assert_eq!(orig_corners, prev_corners);
    assert!(preview.len() < full.len());
}

#[test]
fn smoothed_corners_start_on_painted_ink_and_join_the_straight_edges() {
    let covers = |dab: &Dab, at: [f64; 2]| (0..=64).any(|i| {
        let left = 1.0 - f64::from(i) / 64.0;
        let radius = f64::from(dab.radii[0]) + (f64::from(dab.previous[0]) - f64::from(dab.radii[0])) * left;
        let center = [f64::from(dab.center.x) - f64::from(dab.motion[0]) * left, f64::from(dab.center.y) - f64::from(dab.motion[1]) * left];
        (at[0] - center[0]).hypot(at[1] - center[1]) <= radius * (0.5 + 0.5 * f64::from(dab.hardness))
    });
    for preset in [DefaultBrushPreset::Monoline, DefaultBrushPreset::GPen, DefaultBrushPreset::PermanentFineMarker] {
        for deg in [50.0f32, 90.0, 130.0] {
            let mut brush = layer_core::default_brush(preset);
            (brush.diameter, brush.corner_sharpness, brush.taper.mode) = (34.0, 1.0, TaperMode::Off);
            assert!(brush.stabilization.strength > 0.0);
            let dabs = generate_dabs(&brush, &corner_points(deg, 0.0, 160.0, 3.5, |_| 1.0));
            let groups = corner_groups(&dabs);
            assert_eq!(groups.len(), 1, "{preset:?} {deg}");
            let first = groups[0][0];
            let start = Point { x: first.center.x - first.motion[0], y: first.center.y - first.motion[1] };
            let body: Vec<Dab> = dabs.iter().copied().filter(|dab| !is_corner_dab(dab)).collect();
            assert!(body.iter().any(|dab| dab.center.distance(start) < 1e-3 && (dab.radii[0] - first.previous[0]).abs() < 1e-3),
                "{preset:?} {deg}: the point starts off the line");
            let half = f64::from(deg * 0.5).to_radians();
            let radius = f64::from(first.previous[0]) * (0.5 + 0.5 * f64::from(first.hardness));
            let tip = 200.0 + radius / half.sin();
            let end = groups[0].last().unwrap();
            let miss = (f64::from(end.center.x) - tip).hypot(f64::from(end.center.y) - 200.0) / radius;
            assert!(miss < 0.03, "{preset:?} {deg}: the tip misses the corner by {miss:.3} radii");
            for side in [-1.0, 1.0] {
                for i in 1..=30 {
                    let along = (radius / half.tan() + radius) * f64::from(i) / 30.0 + 0.1 * radius;
                    let at = [tip - half.cos() * along - half.sin() * 0.08 * radius, 200.0 + side * (half.sin() * along - half.cos() * 0.08 * radius)];
                    assert!(dabs.iter().any(|dab| covers(dab, at)), "{preset:?} {deg}: dent {along:.1} px from the tip");
                }
            }
        }
    }
}

#[test]
fn live_flattened_bend_finishes_and_resets_corners_across_packets_and_prediction() {
    use layer_core::{BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushTarget, StrokeInk, StrokeInkTip};

    let bend1 = corner_points(60.0, 0.0, 100.0, 2.0, |_| 1.0);
    let last1 = bend1.last().unwrap().position;
    let t1 = bend1.last().unwrap().elapsed_micros;
    let bend2_raw = corner_points(60.0, 0.0, 100.0, 2.0, |_| 1.0);
    let shift2 = [last1.x - bend2_raw[0].position.x + 2.0, last1.y - bend2_raw[0].position.y];
    let mut pts = bend1.clone();
    let bend2_start = pts.len();
    for (i, p) in bend2_raw.iter().enumerate() {
        pts.push(StrokePoint {
            position: Point { x: p.position.x + shift2[0], y: p.position.y + shift2[1] },
            elapsed_micros: t1 + (i as u32 + 1) * 4_000,
            ..*p
        });
    }
    let bend2_vertex = [200.0 + shift2[0], 200.0 + shift2[1]];

    for taper in [TaperMode::Off, TaperMode::Fixed] {
        let brush = solid_ink(1.0, taper);
        assert!(can_sharpen(&brush));
        let down = StrokeInk::from_brush(&brush);
        let flat = StrokeInk { tip: StrokeInkTip::with_aspect(2.5), ..down };
        let changes: Arc<[(u32, StrokeInk)]> = Arc::from([
            (0, down),
            ((bend2_start - 1) as u32, down),
            (bend2_start as u32, flat),
            ((pts.len() - 1) as u32, flat),
        ]);
        let stroke = Stroke::new_with_ink(
            StrokeId(77),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            brush.clone(),
            pts.clone(),
            Some(changes.clone()),
        ).unwrap();
        let mut generated = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut generated);

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(77), &brush);
        let tapered = generator.begin_taper(&brush);
        let mut live = Vec::new();
        for chunk_start in (0..pts.len()).step_by(7) {
            let chunk_end = (chunk_start + 7).min(pts.len());
            let ending = chunk_end == pts.len();
            generator.append_points_with_ink_checked(&pts[chunk_start..chunk_end], chunk_start, &changes, &[], &brush, ending, &mut live, |_, _| true);
            if taper == TaperMode::Off && chunk_end < pts.len() && chunk_end >= bend2_start {
                let mut tip = generator.preview();
                let mut prev_dabs = Vec::new();
                tip.append_points_with_ink_checked(&pts[chunk_end..(chunk_end + 8).min(pts.len())], chunk_end, &changes, &[], &brush, false, &mut prev_dabs, |_, _| true);
                generator.preview_corners(&mut tip, &prev_dabs, &brush);
                let mut pc = Vec::new();
                tip.drain_preview_corners(&mut pc);
                assert!(pc.iter().all(|d| (d.center.x - bend2_vertex[0]).hypot(d.center.y - bend2_vertex[1]) > 15.0));
            }
        }
        generator.finish(&brush, &mut live);
        if tapered { generator.shape_final(&brush, &mut live, 0); }

        let (gen_c, gen_b): (Vec<Dab>, Vec<Dab>) = generated.iter().copied().partition(is_corner_dab);
        let (live_c, live_b): (Vec<Dab>, Vec<Dab>) = live.iter().copied().partition(is_corner_dab);
        assert_eq!(live_b, gen_b, "taper={taper:?}: body dabs match across packets");
        assert_eq!(live_c, gen_c, "taper={taper:?}: corner dabs match across packets");
        assert!(live_b.iter().any(|d| d.radii[1] < d.radii[0] * 0.5), "flattened body dabs emitted");
        let groups = corner_groups(&live);
        assert_eq!(groups.len(), 1, "taper={taper:?}: only first circular bend gets corners");
        assert!(groups[0].iter().all(|d| (d.center.x - 200.0).hypot(d.center.y - 200.0) < 35.0));
    }

    let mut fixed_mapped = solid_ink(1.0, TaperMode::Off);
    fixed_mapped.mappings = Arc::from([BrushMapping {
        sensor: BrushSensor::Pressure, target: BrushTarget::Aspect, combine: BrushCombine::Multiply,
        input_min: 0.0, input_max: 1.0, output_scale: 0.5, output_bias: 0.5, curve: BrushCurve::LINEAR, rule: None,
    }]);
    let mapped_dabs = generate_dabs(&fixed_mapped, &corner_points(60.0, 0.0, 120.0, 2.0, |_| 0.5));
    assert_eq!(corner_groups(&mapped_dabs).len(), 1, "fixed mapped aspect keeps corners");
}
