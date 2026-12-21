use super::brush_blending::Canvas;
use super::*;
use layer_core::authored::PaintHandle;
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{
    BlendSpace, BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushSnapshot, BrushTaper,
    BrushTarget, DefaultBrushPreset, Stroke, StrokeId, StrokePoint, StrokeTool, TaperMode,
};

fn generate_dabs(brush: &BrushSnapshot, points: Vec<StrokePoint>) -> Vec<Dab> {
    let stroke = Stroke::new(
        StrokeId(951),
        SourceTarget::Paint(PaintHandle::from_index(1)),
        StrokeTool::Brush,
        brush.clone(),
        points,
    )
    .unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

fn render_stroke(extent: [u32; 2], brush: &BrushSnapshot, dabs: &[Dab]) -> Vec<[f64; 4]> {
    let mut canvas = Canvas::at(
        DocumentColor { depth: SampleDepth::F32, ..Default::default() },
        BlendSpace::Linear,
        None,
        extent,
    );
    canvas.stroke(21, brush, dabs, dabs.len().max(1), false);
    canvas.composite()
}

fn column_height(pixels: &[[f64; 4]], extent: [u32; 2], x: usize) -> usize {
    let w = extent[0] as usize;
    let h = extent[1] as usize;
    (0..h).filter(|&y| pixels[y * w + x][3] > 0.35).count()
}

fn max_height_in(pixels: &[[f64; 4]], extent: [u32; 2], xs: std::ops::Range<usize>) -> usize {
    xs.map(|x| column_height(pixels, extent, x)).max().unwrap_or(0)
}

fn covered_pixels_in(pixels: &[[f64; 4]], extent: [u32; 2], xs: std::ops::Range<usize>) -> usize {
    xs.map(|x| column_height(pixels, extent, x)).sum()
}

fn add_tilt_mappings(mut brush: BrushSnapshot) -> BrushSnapshot {
    let mut mappings = brush.mappings.to_vec();
    mappings.push(BrushMapping {
        sensor: BrushSensor::TiltMagnitude,
        target: BrushTarget::Aspect,
        combine: BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: -0.45,
        output_bias: 1.0,
        curve: BrushCurve::LINEAR,
    });
    mappings.push(BrushMapping {
        sensor: BrushSensor::TiltMagnitude,
        target: BrushTarget::Rotation,
        combine: BrushCombine::Add,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: 0.45,
        output_bias: 0.0,
        curve: BrushCurve::LINEAR,
    });
    brush.mappings = mappings.into();
    brush
}

fn pt(x: f32, y: f32, pressure: f32, tilt: [f32; 2], elapsed_micros: u32) -> StrokePoint {
    StrokePoint { position: Point { x, y }, pressure, tilt, twist: 0.0, elapsed_micros }
}

fn flick_stroke(y: f32, tilt: [f32; 2]) -> Vec<StrokePoint> {
    (0..=52)
        .map(|i| pt(60.0 + i as f32 * 8.0, y, 0.85, tilt, i * 6_500))
        .collect()
}

fn slow_stop_stroke(y: f32, tilt: [f32; 2], end_speed: f32) -> Vec<StrokePoint> {
    let mut pts = Vec::new();
    let mut t = 0.0_f64;
    let steps = 64usize;
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let x = 60.0 + 416.0 * u;
        if i > 0 {
            let mid = (i as f32 - 0.5) / steps as f32;
            let s = ((mid - 0.52) / 0.48).clamp(0.0, 1.0);
            let smooth = s * s * (3.0 - 2.0 * s);
            let speed = 1100.0 * (1.0 - smooth) + end_speed * smooth;
            t += (416.0 / steps as f64) / f64::from(speed) * 1_000_000.0;
        }
        pts.push(pt(x, y, 0.85, tilt, t.round() as u32));
    }
    pts
}

fn stop_then_lift_stroke(y: f32, tilt: [f32; 2]) -> Vec<StrokePoint> {
    stop_hold_stroke(y, tilt, 450_000)
}

fn stop_hold_stroke(y: f32, tilt: [f32; 2], hold_micros: u32) -> Vec<StrokePoint> {
    let mut pts = flick_stroke(y, tilt);
    let last = *pts.last().unwrap();
    let steps = (hold_micros / 50_000).max(1);
    for step in 1..=steps {
        pts.push(StrokePoint { elapsed_micros: last.elapsed_micros + hold_micros * step / steps, ..last });
    }
    pts
}

fn dwell_dot_stroke(x: f32, y: f32, tilt: [f32; 2], hold_micros: u32) -> Vec<StrokePoint> {
    let mut pts = vec![pt(x, y, 0.85, tilt, 0)];
    if hold_micros > 0 {
        let steps = (hold_micros / 50_000).max(1);
        for step in 1..=steps {
            pts.push(pt(x, y, 0.85, tilt, hold_micros * step / steps));
        }
    }
    pts
}

fn press_then_lift_stroke(x: f32, y: f32, tilt: [f32; 2]) -> Vec<StrokePoint> {
    vec![
        pt(x, y, 0.35, tilt, 0),
        pt(x, y, 0.85, tilt, 60_000),
        pt(x, y, 0.85, tilt, 420_000),
    ]
}

#[test]
fn speed_shaped_ends_render_taper_and_pooling_bulbs_with_and_without_tilt() {
    let extent = [560, 160];
    let tilt_55 = [0.0, 55.0_f32.to_radians()];

    for tilt in [[0.0, 0.0], tilt_55] {
        let mut gpen = add_tilt_mappings(layer_core::default_brush(DefaultBrushPreset::GPen));
        gpen.diameter = 24.0;
        gpen.stabilization.strength = 0.0;
        gpen.taper.mode = TaperMode::Auto;

        let flick_px = render_stroke(extent, &gpen, &generate_dabs(&gpen, flick_stroke(80.0, tilt)));
        let slow_px = render_stroke(extent, &gpen, &generate_dabs(&gpen, slow_stop_stroke(80.0, tilt, 105.0)));
        let stop_px = render_stroke(extent, &gpen, &generate_dabs(&gpen, stop_then_lift_stroke(80.0, tilt)));
        let press_px = render_stroke(extent, &gpen, &generate_dabs(&gpen, press_then_lift_stroke(280.0, 80.0, tilt)));

        let body_h = max_height_in(&flick_px, extent, 210..290);
        let flick_tip = column_height(&flick_px, extent, 466);
        let slow_tail = covered_pixels_in(&slow_px, extent, 410..476);
        let flick_tail = covered_pixels_in(&flick_px, extent, 410..476);
        let stop_tail = covered_pixels_in(&stop_px, extent, 410..476);
        let stop_cap = column_height(&stop_px, extent, 474);
        let press_h = max_height_in(&press_px, extent, 260..300);

        assert!(flick_tip < body_h / 2, "tilt={tilt:?}: GPen flick tapers sharply ({flick_tip} vs {body_h})");
        assert!(slow_tail > flick_tail + 40, "tilt={tilt:?}: GPen slow stop taper is shorter than flick ({slow_tail} vs {flick_tail})");
        assert!(stop_tail > slow_tail + 40, "tilt={tilt:?}: GPen stop-then-lift keeps fuller cap than slow stop ({stop_tail} vs {slow_tail})");
        assert!(stop_cap >= body_h.saturating_sub(3), "tilt={tilt:?}: GPen stop-then-lift has full round cap ({stop_cap} vs {body_h})");
        assert!(press_h >= body_h * 9 / 10, "tilt={tilt:?}: GPen press-then-lift keeps full cap ({press_h} vs {body_h})");

        let mut gpen_fixed = gpen.clone();
        gpen_fixed.taper = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [5.0, 5.0], ..Default::default() };
        let fixed_flick = render_stroke(extent, &gpen_fixed, &generate_dabs(&gpen_fixed, flick_stroke(80.0, tilt)));
        let fixed_stop = render_stroke(extent, &gpen_fixed, &generate_dabs(&gpen_fixed, stop_then_lift_stroke(80.0, tilt)));
        assert_eq!(fixed_flick, fixed_stop, "tilt={tilt:?}: Fixed taper off-path renders identically across lift speeds");

        let mut wet = add_tilt_mappings(layer_core::default_brush(DefaultBrushPreset::WetInk));
        wet.stabilization.strength = 0.0;
        wet.taper.mode = TaperMode::Off;

        let wet_flick = render_stroke(extent, &wet, &generate_dabs(&wet, flick_stroke(80.0, tilt)));
        let wet_slow = render_stroke(extent, &wet, &generate_dabs(&wet, slow_stop_stroke(80.0, tilt, 40.0)));
        let wet_stop = render_stroke(extent, &wet, &generate_dabs(&wet, stop_then_lift_stroke(80.0, tilt)));
        let wet_press = render_stroke(extent, &wet, &generate_dabs(&wet, press_then_lift_stroke(280.0, 80.0, tilt)));
        let wet_tap = render_stroke(extent, &wet, &generate_dabs(&wet, vec![pt(280.0, 80.0, 0.85, tilt, 0)]));

        let wet_body_h = max_height_in(&wet_flick, extent, 210..290);
        let wet_flick_end_h = max_height_in(&wet_flick, extent, 455..495);
        let wet_slow_end_h = max_height_in(&wet_slow, extent, 455..495);
        let wet_stop_end_h = max_height_in(&wet_stop, extent, 455..495);
        let wet_press_h = max_height_in(&wet_press, extent, 240..320);
        let wet_tap_h = max_height_in(&wet_tap, extent, 240..320);

        assert!(wet_flick_end_h <= wet_body_h + 2, "tilt={tilt:?}: WetInk flick does not bulge ({wet_flick_end_h} vs {wet_body_h})");
        assert!(wet_slow_end_h >= wet_body_h + 5, "tilt={tilt:?}: WetInk slow stop bulges wider than body ({wet_slow_end_h} vs {wet_body_h})");
        assert!(wet_stop_end_h >= wet_slow_end_h + 2, "tilt={tilt:?}: WetInk stop-then-lift bulges wider than slow stop ({wet_stop_end_h} vs {wet_slow_end_h})");
        assert!(wet_press_h >= wet_tap_h + 6, "tilt={tilt:?}: WetInk press-then-lift pools wider than quick tap ({wet_press_h} vs {wet_tap_h})");

        if tilt == [0.0, 0.0] {
            let d200 = max_height_in(&render_stroke(extent, &wet, &generate_dabs(&wet, dwell_dot_stroke(280.0, 80.0, tilt, 200_000))), extent, 240..320);
            let d600 = max_height_in(&render_stroke(extent, &wet, &generate_dabs(&wet, dwell_dot_stroke(280.0, 80.0, tilt, 600_000))), extent, 240..320);
            let d1000 = max_height_in(&render_stroke(extent, &wet, &generate_dabs(&wet, dwell_dot_stroke(280.0, 80.0, tilt, 1_000_000))), extent, 240..320);
            let d1800 = max_height_in(&render_stroke(extent, &wet, &generate_dabs(&wet, dwell_dot_stroke(280.0, 80.0, tilt, 1_800_000))), extent, 240..320);
            assert!(
                wet_tap_h < d200 && d200 < d600 && d600 <= d1000 && d1800 <= d1000 + 2,
                "WetInk dwell grows with time up to cap: tap={wet_tap_h} 200ms={d200} 600ms={d600} 1000ms={d1000} 1800ms={d1800}"
            );
            let mid_fillet = column_height(&wet_stop, extent, 452);
            let near_end = column_height(&wet_stop, extent, 466);
            assert!(
                mid_fillet > wet_body_h + 2 && near_end >= mid_fillet,
                "WetInk stop-hold-lift flares smoothly without hard neck: body={wet_body_h} mid_fillet={mid_fillet} near_end={near_end} peak={wet_stop_end_h}"
            );
        }

        let mut wet_stab = add_tilt_mappings(layer_core::default_brush(DefaultBrushPreset::WetInk));
        wet_stab.taper.mode = TaperMode::Off;
        wet_stab.mappings = wet_stab.mappings.iter().copied().filter(|m| m.sensor != layer_core::BrushSensor::Speed).collect();
        let wet_stab_flick = render_stroke(extent, &wet_stab, &generate_dabs(&wet_stab, flick_stroke(80.0, tilt)));
        let wet_stab_start_h = max_height_in(&wet_stab_flick, extent, 45..95);
        let wet_stab_body_h = max_height_in(&wet_stab_flick, extent, 210..290);
        assert!(
            wet_stab_start_h <= wet_stab_body_h + 2,
            "tilt={tilt:?}: stabilized WetInk flick must not form a start bulb ({wet_stab_start_h} vs {wet_stab_body_h})"
        );

        let mut wet_no_pool = wet.clone();
        wet_no_pool.contact.as_mut().unwrap().pooling = 0.0;
        wet_no_pool.mappings = wet_no_pool.mappings.iter().copied().filter(|m| m.sensor != layer_core::BrushSensor::Speed).collect();
        let np_flick = render_stroke(extent, &wet_no_pool, &generate_dabs(&wet_no_pool, flick_stroke(80.0, tilt)));
        let np_stop = render_stroke(extent, &wet_no_pool, &generate_dabs(&wet_no_pool, stop_then_lift_stroke(80.0, tilt)));
        assert_eq!(np_flick, np_stop, "tilt={tilt:?}: pooling=0 renders identically on flick vs stop-then-lift");
    }
}

#[test]
fn a_press_at_a_pending_endpoint_keeps_the_approach_at_its_own_flow() {
    let extent = [224, 128];
    let flow = BrushMapping {
        sensor: BrushSensor::Pressure,
        target: BrushTarget::Flow,
        combine: BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: 1.0,
        output_bias: 0.0,
        curve: BrushCurve::LINEAR,
    };
    let mut flow_only = layer_core::default_brush(DefaultBrushPreset::Fude);
    flow_only.diameter = 64.0;
    flow_only.stabilization.strength = 0.0;
    flow_only.taper.mode = TaperMode::Off;
    flow_only.mappings = vec![flow].into();
    let contact = flow_only.contact.as_mut().unwrap();
    (contact.breakup, contact.pooling) = (0.0, 1.0);
    let mut sized = flow_only.clone();
    sized.mappings = vec![BrushMapping::pressure_size(), flow].into();

    for (label, brush) in [("flow only", flow_only), ("pressure size", sized)] {
        let approach: Vec<_> = [(32.5, 0), (64.5, 8_000), (96.5, 16_000), (128.5, 24_000), (158.5, 31_500)]
            .map(|(x, t)| pt(x, 64.5, 0.25, [0.0, 0.0], t))
            .to_vec();
        let mut unpressed = approach.clone();
        unpressed.push(pt(158.5, 64.5, 0.25, [0.0, 0.0], 32_500));
        for tilt in [[0.0, 0.0], [0.5, 0.3]] {
            let mut pressed = approach.clone();
            pressed.push(pt(158.5, 64.5, 1.0, tilt, 331_500));
            pressed.push(pt(158.5, 64.5, 1.0, tilt, 332_500));
            let plain = render_stroke(extent, &brush, &generate_dabs(&brush, unpressed.clone()));
            let held = render_stroke(extent, &brush, &generate_dabs(&brush, pressed.clone()));
            let alpha = |pixels: &[[f64; 4]]| pixels[64 * extent[0] as usize + 104][3];
            assert!(alpha(&plain) < 0.5, "{label} {tilt:?}: the approach is drawn at quarter flow ({})", alpha(&plain));
            assert!((alpha(&held) - alpha(&plain)).abs() < 0.02, "{label} {tilt:?}: the press keeps the approach flow ({} vs {})", alpha(&held), alpha(&plain));

            pressed.pop();
            pressed.push(pt(190.5, 64.5, 1.0, tilt, 339_500));
            pressed.push(pt(190.5, 64.5, 1.0, tilt, 340_500));
            let dabs = generate_dabs(&brush, pressed);
            let approach_flow = dabs.iter().find(|dab| dab.center.x == 128.5).unwrap().flow;
            let at_end: Vec<_> = dabs.iter().enumerate().filter(|(_, dab)| dab.center.x == 158.5).collect();
            let (&(_, moving), &(press_index, press)) = (at_end.first().unwrap(), at_end.last().unwrap());
            assert!(moving.motion != [0.0, 0.0] && (moving.flow - approach_flow).abs() < 1e-4, "{label} {tilt:?}: the approach ends at its own flow ({} vs {approach_flow})", moving.flow);
            assert!(press.motion == [0.0, 0.0] && press.flow > 3.0 * approach_flow, "{label} {tilt:?}: the press draws in place at the held pressure ({})", press.flow);
            let next = dabs[press_index + 1];
            assert_eq!(next.previous, [press.radii[0], press.radii[1], press.rotation[0], press.rotation[1]], "{label} {tilt:?}: the next span starts from the held pose");
        }
    }
}

#[test]
fn a_stationary_move_before_a_press_keeps_the_approach_at_its_own_flow() {
    let extent = [224, 128];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
    brush.diameter = 64.0;
    brush.stabilization.strength = 0.0;
    brush.stabilization.pressure_smoothing = 0.0;
    brush.taper.mode = TaperMode::Off;
    brush.mappings = vec![BrushMapping {
        sensor: BrushSensor::TiltMagnitude,
        target: BrushTarget::Flow,
        combine: BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: 0.75,
        output_bias: 0.25,
        curve: BrushCurve::LINEAR,
    }]
    .into();
    let contact = brush.contact.as_mut().unwrap();
    (contact.breakup, contact.pooling) = (0.0, 1.0);

    let approach: Vec<_> = [(32.5, 0), (64.5, 8_000), (96.5, 16_000), (128.5, 24_000), (158.5, 31_500)]
        .map(|(x, t)| pt(x, 64.5, 0.25, [0.0, 0.0], t))
        .to_vec();
    let mut unpressed = approach.clone();
    unpressed.push(pt(158.5, 64.5, 0.25, [0.0, 0.0], 32_500));
    let mut pressed = approach;
    pressed.push(pt(158.5, 64.5, 0.25, [1.0, 0.0], 35_500));
    pressed.push(pt(158.5, 64.5, 1.0, [1.0, 0.0], 331_500));
    pressed.push(pt(158.5, 64.5, 1.0, [1.0, 0.0], 332_500));
    let plain = render_stroke(extent, &brush, &generate_dabs(&brush, unpressed));
    let held = render_stroke(extent, &brush, &generate_dabs(&brush, pressed.clone()));
    let alpha = |pixels: &[[f64; 4]]| pixels[64 * extent[0] as usize + 104][3];
    assert!((alpha(&held) - alpha(&plain)).abs() < 0.02, "the press keeps the approach flow ({} vs {})", alpha(&held), alpha(&plain));

    pressed.pop();
    pressed.push(pt(190.5, 64.5, 1.0, [1.0, 0.0], 339_500));
    pressed.push(pt(190.5, 64.5, 1.0, [1.0, 0.0], 340_500));
    let dabs = generate_dabs(&brush, pressed);
    let approach_flow = dabs.iter().find(|dab| dab.center.x == 128.5).unwrap().flow;
    let at_end: Vec<_> = dabs.iter().enumerate().filter(|(_, dab)| dab.center.x == 158.5).collect();
    let (&(_, moving), &(press_index, press)) = (at_end.first().unwrap(), at_end.last().unwrap());
    assert!(moving.motion != [0.0, 0.0] && (moving.flow - approach_flow).abs() < 1e-4, "the approach ends at its own flow ({} vs {approach_flow})", moving.flow);
    assert!(press.motion == [0.0, 0.0] && press.flow > 3.0 * approach_flow, "the press draws in place at the held tilt ({})", press.flow);
    let next = dabs[press_index + 1];
    assert_eq!(next.previous, [press.radii[0], press.radii[1], press.rotation[0], press.rotation[1]], "the next span starts from the held pose");
}
