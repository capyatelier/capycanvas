// Included inside canvas::tests so this checks production capture against the
// actual live predictor state and backend, without a second input model.
#[test]
#[cfg(feature = "prediction-bench")]
fn recorded_production_queries_replay_exactly() {
    let (mut input, mut engine) = engine("recording", 512, 512);
    let mut brush = engine.configured_brush().clone();
    brush.stabilization.strength = 0.;
    engine.set_brush(brush).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            ..Default::default()
        })
        .unwrap();
    let pressure:PressureCurve=layer_core::PressureResponse::try_from(vec![[0.,0.],[0.5,0.],[1.,1.]]).unwrap().into();
    engine.set_pressure_curve(pressure.clone());
    engine
        .recording
        .lock()
        .unwrap()
        .start("engine-test")
        .unwrap();
    let mut expected = Vec::new();
    for i in 0..40 {
        let event = event(
            i * 4 + 1,
            if i == 0 {
                PenPhase::Down
            } else {
                PenPhase::Move
            },
            20. + i as f32 * 4.,
        );
        engine.record_raw_input(event, TRANSFORM);
        input.push(event).unwrap();
        engine.process_input().unwrap();
        let now = engine
            .builder
            .elapsed_micros_at(event.timestamp_ns)
            .unwrap();
        let active = engine.active_stroke.as_ref().unwrap();
        let mut predictor = active.tip.prediction.clone();
        let forecast = predictor
            .estimate_for(
                engine.builder.real_points(),
                engine.builder.predicted_points(),
                now + 8000,
                now,
                engine.view.document_to_surface,
                InstantFeedbackConfig {
                    use_platform_prediction: false,
                    ..active.feedback
                },
            )
            .unwrap();
        expected.push(forecast.point.position);
        engine
            .render_frame_for(event.timestamp_ns, event.timestamp_ns + 8_000_000)
            .unwrap();
    }
    let end = event(162, PenPhase::Up, 176.);
    engine.record_raw_input(end, TRANSFORM);
    input.push(end).unwrap();
    engine.render_frame_at(end.timestamp_ns).unwrap();
    engine
        .recording
        .lock()
        .unwrap()
        .stop(crate::recording::StopReason::Manual);
    let bytes = engine.recording.lock().unwrap().bytes().unwrap();
    let records = crate::recording::read(bytes.as_slice()).unwrap();
    let raw: Vec<_> = records
        .iter()
        .filter_map(|r| {
            if let crate::recording::Record::Raw { event, .. } = r {
                Some(event)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(raw.len(), 41);
    assert_eq!(raw[0].pressure, 0.8);
    let mapped=pressure.map(raw[0].pressure);assert_ne!(mapped,raw[0].pressure);
    assert!(records.iter().any(|r| matches!(r, crate::recording::Record::Predictor(crate::recording::Event::Sample(s)) if (s.3-mapped).abs()<1e-6)));
    let mut csv = Vec::new();
    let summary =
        crate::prediction_bench::replay(std::io::BufReader::new(bytes.as_slice()), &mut csv)
            .unwrap();
    assert_eq!(summary.queries, expected.len());
    assert_eq!(summary.samples, 41);
    for (row, point) in String::from_utf8(csv)
        .unwrap()
        .lines()
        .skip(1)
        .zip(expected)
    {
        let columns: Vec<_> = row.split(',').collect();
        assert_eq!(columns[7].parse::<f32>().unwrap(), point.x);
        assert_eq!(columns[8].parse::<f32>().unwrap(), point.y);
    }
}
