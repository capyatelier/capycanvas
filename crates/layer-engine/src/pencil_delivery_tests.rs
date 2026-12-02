struct PencilNoise(u64);

impl PencilNoise {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn normal(&mut self) -> f32 {
        let (a, b) = (self.unit().max(1e-7), self.unit());
        (-2. * a.ln()).sqrt() * (std::f32::consts::TAU * b).cos()
    }
}

#[derive(Clone, Copy)]
struct PencilDelivery {
    platform: bool,
    sensor_noise_px: f32,
    late_delivery: f32,
    missing_prediction: f32,
}

fn pencil_path(elapsed_micros: f64) -> Point {
    let t = elapsed_micros * 1e-6;
    Point {
        x: (300. + 900. * t + 40. * (6. * t).sin()) as f32,
        y: (400. + 120. * (2.5 * t).sin()) as f32,
    }
}

fn pencil_tip_reaches(delivery: PencilDelivery, seed: u64) -> Vec<f32> {
    let (mut input, mut engine) = engine("pencil delivery", 2048, 1024);
    let mut brush = default_brush(DefaultBrushPreset::Pencil);
    brush.stabilization.strength = 0.;
    engine.set_brush(brush).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            use_platform_prediction: delivery.platform,
            prediction_horizon_micros: if delivery.platform { 8_000 } else { 16_000 },
            timestamp_resolution_micros: 1_000,
            ..Default::default()
        })
        .unwrap();
    let mut noise = PencilNoise(seed);
    let start_ns = 1_000_000_000u64;
    let period_micros = 1_000_000. / 240.13;
    let samples: Vec<PenEvent> = (0..300u64)
        .map(|k| {
            let truth = pencil_path(k as f64 * period_micros);
            PenEvent {
                sequence: k + 1,
                timestamp_ns: start_ns + (k as f64 * period_micros) as u64 / 1_000 * 1_000_000,
                phase: if k == 0 {
                    PenPhase::Down
                } else {
                    PenPhase::Move
                },
                surface_position: Point {
                    x: truth.x + delivery.sensor_noise_px * noise.normal(),
                    y: truth.y + delivery.sensor_noise_px * noise.normal(),
                },
                pressure: 0.5,
                flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                ..event(1, PenPhase::Move, 0.)
            }
        })
        .collect();
    let mut delivered = 0;
    let mut corrections = std::collections::VecDeque::new();
    let mut delay_ns = 4_000_000.;
    let mut reaches = Vec::new();
    for tick in 1..140u64 {
        let now = start_ns
            + (tick as f64 * 8_333_333. + 300_000. * f64::from(noise.unit() * 2. - 1.)) as u64;
        delay_ns = if noise.unit() < delivery.late_delivery {
            4_000_000. + 4_166_667. * f64::from(1 + (noise.unit() * 3.) as u32)
        } else {
            (delay_ns - 4_166_667.).max(4_000_000.)
        };
        let first = delivered;
        while delivered < samples.len()
            && samples[delivered].timestamp_ns as f64 <= now as f64 - delay_ns
        {
            input.push(samples[delivered]).unwrap();
            delivered += 1;
        }
        if delivered > first {
            let newest = samples[delivered - 1];
            if newest.timestamp_ns - start_ns > 30_000_000
                && noise.unit() >= delivery.missing_prediction
            {
                let older = samples[delivered.saturating_sub(3)];
                let span = (newest.timestamp_ns - older.timestamp_ns).max(1) as f32;
                let velocity = [
                    (newest.surface_position.x - older.surface_position.x) / span,
                    (newest.surface_position.y - older.surface_position.y) / span,
                ];
                for step in 1..=[1u64, 2, 3, 3, 4, 4][(noise.unit() * 6.) as usize] {
                    let ahead = (step as f64 * period_micros * 1_000.) as u64;
                    input
                        .push(PenEvent {
                            timestamp_ns: newest.timestamp_ns + ahead,
                            surface_position: Point {
                                x: newest.surface_position.x + velocity[0] * ahead as f32,
                                y: newest.surface_position.y + velocity[1] * ahead as f32,
                            },
                            flags: SampleFlags::PREDICTED,
                            ..newest
                        })
                        .unwrap();
                }
            }
            corrections.extend(samples[first..delivered].iter().map(|sample| PenEvent {
                pressure: 0.55,
                flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
                ..*sample
            }));
        }
        while corrections
            .front()
            .is_some_and(|correction: &PenEvent| correction.timestamp_ns + 20_000_000 <= now)
        {
            input.push(corrections.pop_front().unwrap()).unwrap();
        }
        engine.render_frame_for(now, now + 16_666_667).unwrap();
        let Some(&latest) = engine.builder.real_points().last() else {
            continue;
        };
        if latest.elapsed_micros <= 60_000 {
            continue;
        }
        let here = pencil_path(f64::from(latest.elapsed_micros));
        let ahead = pencil_path(f64::from(latest.elapsed_micros) + 1_000.);
        let direction = [ahead.x - here.x, ahead.y - here.y];
        let length = direction[0].hypot(direction[1]);
        reaches.push(
            engine
                .backend()
                .preview
                .iter()
                .map(|dab| {
                    ((dab.center.x - latest.position.x) * direction[0]
                        + (dab.center.y - latest.position.y) * direction[1])
                        / length
                })
                .fold(0f32, f32::max),
        );
    }
    reaches
}

fn pencil_tip_retractions(delivery: PencilDelivery) -> usize {
    (1..=8)
        .map(|seed| {
            let reaches = pencil_tip_reaches(delivery, seed);
            (1..reaches.len().saturating_sub(3))
                .filter(|&frame| {
                    let before = reaches[frame - 1];
                    before > 2.
                        && reaches[frame] < 0.5 * before
                        && reaches[frame + 1..=frame + 3]
                            .iter()
                            .any(|reach| *reach >= 0.5 * before)
                })
                .count()
        })
        .sum()
}

#[test]
fn pencil_batches_that_arrive_late_keep_the_predicted_tip() {
    for platform in [true, false] {
        let delivery = PencilDelivery {
            platform,
            sensor_noise_px: 0.,
            late_delivery: 0.15,
            missing_prediction: 0.,
        };
        assert_eq!(
            pencil_tip_retractions(delivery),
            0,
            "platform prediction {platform}"
        );
    }
}

#[test]
fn pencil_events_without_predictions_keep_the_platform_tip() {
    let delivery = PencilDelivery {
        platform: true,
        sensor_noise_px: 0.,
        late_delivery: 0.,
        missing_prediction: 0.08,
    };
    assert_eq!(pencil_tip_retractions(delivery), 0);
}

#[test]
fn pencil_sensor_noise_keeps_the_platform_tip() {
    let delivery = PencilDelivery {
        platform: true,
        sensor_noise_px: 0.2,
        late_delivery: 0.15,
        missing_prediction: 0.08,
    };
    assert_eq!(pencil_tip_retractions(delivery), 0);
}

#[test]
fn pencil_lifts_take_the_force_corrections_that_follow_them() {
    let force = |k: usize| if k < 8 { 0.6 } else { 0.6 * ((14 - k) as f32 / 7.).powi(2) };
    let never = 12;
    let curve: PressureCurve = layer_core::PressureResponse::default().into();
    for enabled in [true, false] {
        for strength in [0., 0.1] {
            for late_ns in [500_000u64, 17_000_000] {
                let label = format!("prediction {enabled}, smoothing {strength}, last updates {late_ns} ns after the lift");
                let (mut input, mut engine) = engine("pencil lift", 2048, 512);
                engine.set_instant_feedback(InstantFeedbackConfig { enabled, ..Default::default() }).unwrap();
                let mut brush = default_brush(DefaultBrushPreset::Pencil);
                brush.stabilization.strength = strength;
                engine.set_brush(brush).unwrap();
                engine.set_pressure_curve(curve.clone());
                let start = 1_000_000_000u64;
                let samples: Vec<PenEvent> = (0..14)
                    .map(|k| PenEvent {
                        sequence: k as u64 + 1,
                        timestamp_ns: start + k as u64 * 4_166_667,
                        phase: if k == 0 { PenPhase::Down } else { PenPhase::Move },
                        surface_position: Point { x: 100. + 40. * k as f32, y: 256. },
                        pressure: if k < 5 { 0.08 } else { force(k - 5) },
                        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                        ..event(1, PenPhase::Move, 0.)
                    })
                    .collect();
                let lift = PenEvent {
                    sequence: 15,
                    timestamp_ns: samples[13].timestamp_ns + 8_333_333,
                    phase: PenPhase::Up,
                    pressure: 0.,
                    flags: SampleFlags::PRIMARY,
                    ..samples[13]
                };
                let lifted = lift.timestamp_ns + 1_000_000;
                let awaiting = |k: usize| samples[k].timestamp_ns + 21_000_000 > lifted;
                let mut deliveries: Vec<(u64, PenEvent)> = samples
                    .iter()
                    .map(|sample| (sample.timestamp_ns + 1_000_000, *sample))
                    .chain(samples.iter().enumerate().filter(|(k, _)| *k != never).map(|(k, sample)| {
                        let due = if awaiting(k) { lifted + late_ns } else { sample.timestamp_ns + 21_000_000 };
                        (due, PenEvent { pressure: force(k), flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*sample })
                    }))
                    .chain([(lifted, lift)])
                    .collect();
                deliveries.sort_by_key(|(due, event)| (*due, event.flags.contains(SampleFlags::CORRECTION)));
                engine.render_frame_for(start, start + 14_500_000).unwrap();
                let mut delivered = 0;
                let mut stroke = None;
                let mut released = None;
                let pressures = |points: &[layer_core::StrokePoint]| points[..14].iter().map(|point| point.pressure).collect::<Vec<_>>();
                for frame in 1..40u64 {
                    let now = start + frame * 8_333_333;
                    while delivered < deliveries.len() && deliveries[delivered].0 <= now {
                        input.push(deliveries[delivered].1).unwrap();
                        delivered += 1;
                    }
                    engine.render_frame_for(now, now + 14_500_000).unwrap();
                    stroke = stroke.or_else(|| engine.completed_stroke.clone());
                    if released.is_none() && (engine.pending_up.is_some() || stroke.is_some()) {
                        released = Some(pressures(stroke.as_ref().map_or(engine.builder.real_points(), |stroke| &stroke.points)));
                    }
                }
                let stroke = stroke.unwrap_or_else(|| panic!("{label}: the stroke closes"));
                let micros = |event: PenEvent| ((event.timestamp_ns - start) / 1_000) as f32;
                let anchor = (0..14).rev().find(|&k| !awaiting(k)).unwrap();
                let ramped: Vec<f32> = (0..14)
                    .map(|k| if !awaiting(k) { curve.map(force(k)) } else {
                        let along = (micros(samples[k]) - micros(samples[anchor])) / (micros(samples[13]) - micros(samples[anchor]));
                        curve.map(force(anchor) + (lift.pressure - force(anchor)) * along)
                    })
                    .collect();
                let stored: Vec<f32> = (0..14).map(|k| if k == never { ramped[k] } else { curve.map(force(k)) }).collect();
                let near = |drawn: &[f32], expected: &[f32]| drawn.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5);
                assert!(near(&pressures(&stroke.points), &stored),
                    "{label}: the stored stroke keeps the Pencil's measured force, and the ramp where no update came: {:?} != {stored:?}", pressures(&stroke.points));
                let released = released.unwrap_or_else(|| panic!("{label}: the lift is drawn"));
                let shown = if late_ns < 8_333_333 { &stored } else { &ramped };
                assert!(near(&released, shown), "{label}: the release frame ramps the force still awaiting updates to the lift: {released:?} != {shown:?}");
                let mut replay = Vec::new();
                DabGenerator::generate(&stroke, engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend().persistent, replay, "{label}: the canvas shows the stored stroke");
            }
        }
    }
}

#[test]
fn held_pencil_samples_preview_the_smoothed_ink_they_commit() {
    let (mut input, mut engine) = engine("held pencil preview", 2048, 1024);
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Pencil);
    brush.stabilization.strength = 0.1;
    engine.set_brush(brush).unwrap();
    let start = 1_000_000_000u64;
    let samples: Vec<PenEvent> = (0..60u64)
        .map(|k| {
            let seconds = k as f32 * 4_166_667e-9;
            PenEvent {
                sequence: k + 1,
                timestamp_ns: start + k * 4_166_667,
                phase: if k == 0 { PenPhase::Down } else { PenPhase::Move },
                surface_position: Point { x: 200. + 1500. * seconds, y: 500. + 150. * (std::f32::consts::TAU * 4. * seconds).sin() },
                pressure: 0.6,
                flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                ..event(1, PenPhase::Move, 0.)
            }
        })
        .collect();
    let lift = PenEvent { sequence: 61, timestamp_ns: samples[59].timestamp_ns + 4_166_667, phase: PenPhase::Up, flags: SampleFlags::PRIMARY, ..samples[59] };
    let mut deliveries: Vec<(u64, PenEvent)> = samples
        .iter()
        .flat_map(|sample| [(sample.timestamp_ns + 1_000_000, *sample),
            (sample.timestamp_ns + 21_000_000, PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*sample })])
        .chain([(lift.timestamp_ns + 1_000_000, lift)])
        .collect();
    deliveries.sort_by_key(|(due, event)| (*due, event.flags.contains(SampleFlags::CORRECTION)));
    let mut delivered = 0;
    let mut shown = Vec::new();
    let mut closed = false;
    for frame in 1..60u64 {
        let now = start + frame * 8_333_333;
        while delivered < deliveries.len() && deliveries[delivered].0 <= now {
            input.push(deliveries[delivered].1).unwrap();
            delivered += 1;
        }
        engine.render_frame_for(now, now + 8_333_333).unwrap();
        shown.extend(engine.backend().preview.iter().filter(|dab| !dab.is_completion() && dab.preview_tag() != layer_render::DabPreview::LiftOnly).map(|dab| (frame, dab.center)));
        closed |= engine.completed_stroke.is_some();
    }
    assert!(closed, "the stroke closes");
    assert!(!shown.is_empty(), "held samples are previewed");
    let committed: Vec<(Point, Point)> = engine.backend().persistent.iter().filter(|dab| !dab.is_completion())
        .map(|dab| (Point { x: dab.center.x - dab.motion[0], y: dab.center.y - dab.motion[1] }, dab.center)).collect();
    let off_ink = |point: Point| committed.iter().map(|&(from, to)| {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let along = (((point.x - from.x) * dx + (point.y - from.y) * dy) / (dx * dx + dy * dy).max(f32::EPSILON)).clamp(0., 1.);
        (point.x - from.x - along * dx).hypot(point.y - from.y - along * dy)
    }).fold(f32::INFINITY, f32::min);
    let (frame, center) = shown.iter().copied().max_by(|a, b| off_ink(a.1).total_cmp(&off_ink(b.1))).unwrap();
    assert!(off_ink(center) < 0.5, "frame {frame} previews ink at {center:?}, {} px from the committed stroke", off_ink(center));
}

#[test]
fn native_and_engine_predicted_tips_share_one_taper() {
    for platform in [false, true] {
        for strength in [0., 0.1] {
            let label = format!("platform prediction {platform}, smoothing {strength}");
            let (mut input, mut engine) = engine("shared taper", 512, 128);
            engine
                .set_instant_feedback(InstantFeedbackConfig {
                    use_platform_prediction: platform,
                    prediction_horizon_micros: 16_000,
                    ..Default::default()
                })
                .unwrap();
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            brush.diameter = 10.;
            brush.stabilization.strength = strength;
            engine.set_brush(brush).unwrap();
            let mut last = event(1, PenPhase::Down, 20.);
            for i in 0..41u64 {
                last = PenEvent {
                    sequence: i + 1,
                    timestamp_ns: 1_000_000_000 + i * 4_000_000,
                    phase: if i == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 20. + 4. * i as f32, y: 40. },
                    ..last
                };
                input.push(last).unwrap();
                if platform && i > 0 {
                    for step in 1..=3u64 {
                        input
                            .push(PenEvent {
                                timestamp_ns: last.timestamp_ns + step * 4_000_000,
                                surface_position: Point { x: last.surface_position.x + 4. * step as f32, y: 40. },
                                flags: SampleFlags::PREDICTED,
                                ..last
                            })
                            .unwrap();
                    }
                }
                engine.render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000).unwrap();
            }
            assert_eq!(engine.metrics().platform_prediction_frames > 0, platform, "{label}");
            let preview = &engine.backend().preview;
            let tip = preview.iter().max_by(|a, b| a.center.x.total_cmp(&b.center.x)).unwrap();
            let body = preview.iter().map(|dab| dab.radii[0]).fold(0f32, f32::max);
            assert!(tip.center.x > last.surface_position.x + 4., "{label}: the tip runs ahead of the pen");
            assert!((tip.radii[0] / body - 0.75).abs() < 0.01, "{label}: tip radius {} of {body}", tip.radii[0]);
        }
    }
}
