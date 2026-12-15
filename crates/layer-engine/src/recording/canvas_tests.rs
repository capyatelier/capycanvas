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

#[test]
fn each_recorded_contact_keeps_the_settings_and_layer_it_was_queued_with() {
    let (mut input, mut engine) = engine("contact", 256, 256);
    let layer = engine.document().working.occurrence.unwrap();
    let mut brush = engine.configured_brush().clone();
    brush.diameter = 17.;
    engine.set_brush(brush.clone()).unwrap();
    engine.set_ruler_snapping(Some(12.));
    let tilt = crate::TiltCurve::new(&layer_core::TiltCalibration::default(), layer_core::TiltAxes::default());
    engine.recording.lock().unwrap().start("engine-test").unwrap();
    for stroke in 0..2u64 {
        let down = event(stroke * 10 + 1, PenPhase::Down, 40.);
        input.push(down).unwrap();
        engine.capture_queued_contact(down);
        engine.set_brush(BrushSnapshot { diameter: 40., ..brush.clone() }).unwrap();
        engine.set_ruler_snapping(None);
        input.push(event(stroke * 10 + 5, PenPhase::Up, 80.)).unwrap();
        engine.render_frame_at((stroke * 10 + 6) * 1_000_000).unwrap();
        engine.set_brush(brush.clone()).unwrap();
        engine.set_ruler_snapping(Some(12.));
    }
    engine.recording.lock().unwrap().stop(crate::recording::StopReason::Manual);
    let records = crate::recording::read(engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
    let contacts: Vec<crate::recording::Contact> = records.windows(2).filter_map(|pair| match pair {
        [crate::recording::Record::Begin { .. }, crate::recording::Record::Contact(json)] => Some(serde_json::from_str(json).unwrap()),
        _ => None,
    }).collect();
    let artwork = &engine.document().artwork;
    assert_eq!(contacts.len(), 2);
    assert_eq!(contacts[1].stroke, contacts[0].stroke + 1);
    for contact in &contacts {
        assert_eq!(contact.brush, brush);
        assert_eq!(contact.ruler_snapping, Some(12.));
        assert_eq!(contact.tilt, tilt);
        assert_eq!(contact.layer, artwork.occurrences.id(layer));
        assert!(!contact.selection);
        let working = contact.working(artwork, layer_core::WorkingState::default()).unwrap();
        assert_eq!((working.occurrence, working.target), (Some(layer), engine.document().working.target));
    }
}
