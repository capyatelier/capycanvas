use super::*;
use crate::{PenPhase, SampleFlags, ToolKind};
use layer_core::Point;

fn pen() -> PenEvent {
    PenEvent {
        device_id: 0xfedcba9876543210,
        sequence: 37,
        timestamp_ns: 9_876_543_210,
        view_revision: 99,
        surface_position: Point {
            x: -12.345,
            y: 4096.125,
        },
        pressure: 0.12345679,
        tilt_radians: [-0.2, 0.7],
        twist_radians: 1.25,
        distance: 0.3,
        phase: PenPhase::Move,
        tool: ToolKind::Eraser,
        flags: SampleFlags(0x3e),
    }
}

#[test]
fn shared_capture_can_stop_save_and_restart_without_losing_its_enabled_flag() {
    let recording = Recording::default();
    let parked = recording.clone();
    for _ in 0..2 {
        assert!(!recording.is_active());
        recording.lock().unwrap().start("test").unwrap();
        assert!(parked.is_active());
        parked.raw(pen(), ViewTransform::IDENTITY, PressureCurve::default());
        assert_eq!(recording.lock().unwrap().status().raw_events, 1);
        parked.lock().unwrap().stop(StopReason::Manual);
        assert!(!recording.is_active());
        recording.lock().unwrap().saved();
    }
}

#[test]
fn raw_roundtrip_is_lossless_and_keeps_duplicates_and_delivery_order() {
    let mut recorder = Recorder::default();
    assert!(recorder.data.is_empty());
    recorder.raw(pen(), ViewTransform::IDENTITY, PressureCurve::default());
    assert!(recorder.data.is_empty());
    recorder.start("test").unwrap();
    let mut events = vec![
        pen(),
        pen(),
        PenEvent {
            timestamp_ns: pen().timestamp_ns - 1000,
            ..pen()
        },
    ];
    events.push(PenEvent {
        flags: SampleFlags::PREDICTED,
        ..pen()
    });
    for &event in &events {
        recorder.raw(event, ViewTransform::IDENTITY, PressureCurve::default());
    }
    recorder.stop(StopReason::Manual);
    assert_eq!(recorder.status().raw_events, 4);
    let bytes = recorder.bytes().unwrap();
    assert_eq!(
        bytes,
        recorder.bytes().unwrap(),
        "cancel/retry retains exactly the same recording"
    );
    assert!(recorder.start("test").is_err());
    let decoded: Vec<_> = read(bytes.as_slice())
        .unwrap()
        .into_iter()
        .filter_map(|r| {
            if let Record::Raw { event, .. } = r {
                Some(event)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(decoded, events);
    recorder.saved();
    assert_eq!(recorder.data.capacity(), 0);
    recorder.start("test").unwrap();
}

#[test]
fn idle_timeout_and_size_limit_finish_valid_interrupted_contacts() {
    for reason in [StopReason::Duration, StopReason::Size] {
        let mut recorder = Recorder::default();
        recorder.start("test").unwrap();
        recorder.begin(
            100,
            Policy {
                config: Default::default(),
                transform: [1., 0., 0., 1., 0., 0.],
            },
            String::new,
        );
        recorder.event(Event::Sample(Sample(0, 1., 2., 0.7, 0., 0., 0.)));
        if reason == StopReason::Duration {
            recorder.started =
                Some(Instant::now() - std::time::Duration::from_secs(MAX_DURATION_SECS));
        } else {
            // Fill with real framed records, so the test also decodes the cap.
            while recorder.data.len() < MAX_BYTES - 4096 {
                recorder.append(Record::Raw {
                    delivery_ns: 0,
                    event: pen(),
                    transform: ViewTransform::IDENTITY,
                    pressure: layer_core::PressureResponse::linear(),
                });
            }
        }
        let status = recorder.status();
        assert!(!status.recording && status.ready);
        assert_eq!(status.reason, Some(reason));
        if reason == StopReason::Duration {
            assert_eq!(status.elapsed_seconds, MAX_DURATION_SECS);
        }
        assert!(status.bytes <= MAX_BYTES);
        let before = recorder.data.len();
        recorder.raw(pen(), ViewTransform::IDENTITY, PressureCurve::default());
        assert_eq!(before, recorder.data.len());
        let records = read(recorder.bytes().unwrap().as_slice()).unwrap();
        assert!(matches!(
            records[records.len() - 2],
            Record::End {
                interrupted: true,
                ..
            }
        ));
        assert!(matches!(records.last(), Some(Record::Footer { reason: r, .. }) if *r == reason));
    }
}

#[test]
fn rejects_truncation_corruption_unsupported_versions_and_incomplete_streams() {
    let mut recorder = Recorder::default();
    recorder.start("test").unwrap();
    recorder.stop(StopReason::Manual);
    let bytes = recorder.bytes().unwrap();
    for end in 0..bytes.len() {
        assert!(read(&bytes[..end]).is_err(), "accepted truncation at {end}");
    }
    let mut corrupt = bytes.clone();
    let n = corrupt.len();
    corrupt[n - 7] ^= 1;
    assert!(read(corrupt.as_slice()).is_err());
    for version in *b"29" {
        let mut unknown = bytes.clone();
        unknown[7] = version;
        assert!(read(unknown.as_slice()).is_err());
    }
    assert!(read(compress(&[]).unwrap().as_slice()).is_err());
}

#[cfg(feature = "prediction-bench")]
#[test]
fn empty_and_queryless_recordings_replay_without_nan() {
    for contact in [false, true] {
        let mut r = Recorder::default();
        r.start("test").unwrap();
        if contact {
            r.begin(
                1,
                Policy {
                    config: Default::default(),
                    transform: [1., 0., 0., 1., 0., 0.],
                },
                String::new,
            );
            r.event(Event::Sample(Sample(0, 0., 0., 0.5, 0., 0., 0.)));
        }
        r.stop(StopReason::Manual);
        let summary = crate::prediction_bench::replay(
            std::io::BufReader::with_capacity(1, r.bytes().unwrap().as_slice()),
            std::io::sink(),
        )
        .unwrap();
        assert_eq!(summary.queries, 0);
        assert!(summary.prediction_coverage.is_finite());
    }
}

#[test]
fn correction_metadata_retains_curve_before_engine_observation_is_processed() {
    let mut recorder=Recorder::default();recorder.start("test").unwrap();
    let original:PressureCurve=layer_core::PressureResponse::default().into();
    let event=PenEvent {phase:PenPhase::Down,flags:SampleFlags::ESTIMATED,..pen()};
    recorder.raw(event,ViewTransform::IDENTITY,original.clone());
    let correction=PenEvent {phase:PenPhase::Move,flags:SampleFlags::CORRECTION,pressure:0.8,..event};
    recorder.raw(correction,ViewTransform::IDENTITY,PressureCurve::default());
    recorder.stop(StopReason::Manual);
    let records=read(recorder.bytes().unwrap().as_slice()).unwrap();
    let raw:Vec<_>=records.iter().filter_map(|r|if let Record::Raw {event,pressure,..}=r {Some((event,pressure))} else {None}).collect();
    assert_eq!(raw.len(),2);assert_eq!(raw[1].0.pressure,0.8);assert_eq!(raw[1].1,&layer_core::PressureResponse::from(original));
    assert!(recorder.estimated_pressure.is_empty());
}

#[test]
fn fixed_tablet_recordings_preserve_linear_calibration_and_raw_input_counts() {
    for (data,count) in [(include_bytes!("../../tests/data/movink14.capystrokes").as_slice(),28245),
        (include_bytes!("../../tests/data/wacom-pro-27.capystrokes").as_slice(),26444)] {
        let records=read(data).unwrap();
        let mut raw=0;
        for record in records {
            if let Record::Raw {event,pressure,..}=record {
                assert_eq!(pressure.points(),&[[0.,0.],[1.,1.]]);
                assert_eq!(pressure.map(event.pressure),event.pressure.clamp(0.,1.));raw+=1;
            }
        }
        assert_eq!(raw,count);
    }
}

#[test]
fn version_five_keeps_the_starting_picture_ahead_of_contacts_and_their_settings() {
    let mut recorder = Recorder::default();
    recorder.picture(vec![1; 3]);
    recorder.start("test").unwrap();
    let package: Vec<u8> = (0..PICTURE_CHUNK_BYTES * 2 + 5).map(|i| (i % 253) as u8).collect();
    let budget = recorder.status().bytes;
    recorder.picture(package.clone());
    assert_eq!(recorder.status().bytes, budget, "the picture is outside the pen input budget");
    let policy = Policy { config: Default::default(), transform: [1., 0., 0., 1., 0., 0.] };
    recorder.begin(100, policy, || r#"{"stroke":7}"#.into());
    recorder.event(Event::Sample(Sample(0, 1., 2., 0.7, 0., 0., 0.)));
    recorder.end(false);
    recorder.stop(StopReason::Manual);
    let bytes = recorder.bytes().unwrap();
    assert_eq!(&bytes[..8], b"CAPYPEN5");
    let records = read(bytes.as_slice()).unwrap();
    let Record::Metadata(metadata) = &records[0] else { panic!("metadata comes first") };
    assert_eq!(serde_json::from_str::<serde_json::Value>(metadata).unwrap()["version"], 5);
    let chunks: Vec<_> = records[1..4].iter().map(|record| match record { Record::Picture(chunk) => chunk.as_slice(), other => panic!("{other:?}") }).collect();
    assert_eq!(chunks.concat(), package);
    assert!(matches!(records[4], Record::Begin { id: 1, timestamp_ns: 100, .. }));
    assert!(matches!(&records[5], Record::Contact(contact) if contact == r#"{"stroke":7}"#));
    assert!(matches!(records.last(), Some(Record::Footer { records: count, .. }) if *count == records.len() as u64 - 1));
    recorder.saved();
    recorder.start("test").unwrap();
    recorder.stop(StopReason::Manual);
    assert!(!read(recorder.bytes().unwrap().as_slice()).unwrap().iter().any(|record| matches!(record, Record::Picture(_))));
}

#[test]
fn timed_ink_records_preserve_multiple_entries_at_one_ordinal_and_final_silence() {
    let mut recorder = Recorder::default();
    recorder.start("test").unwrap();
    let policy = Policy { config: Default::default(), transform: [1., 0., 0., 1., 0., 0.] };
    recorder.begin(100, policy, || r#"{"stroke":9}"#.into());
    let ink = layer_core::StrokeInk { diameter: 40.0, flow: 0.5, color: [1.0; 4], secondary: [0.0; 4], tip: Default::default(), linked: Default::default() };
    let e0 = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: false, ink };
    let e1 = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 0, elapsed_micros: 20_000, second: true, ink };
    recorder.timed_ink(0, 120_000, Some(e0));
    recorder.timed_ink(0, 120_000, Some(e1));
    recorder.timed_ink(0, 150_000, None);
    recorder.end(false);
    recorder.stop(StopReason::Manual);
    let records = read(recorder.bytes().unwrap().as_slice()).unwrap();
    let timed: Vec<_> = records.iter().filter_map(|r| match r {
        Record::TimedInk { contact, ordinal, silence_micros, entry } => Some((*contact, *ordinal, *silence_micros, *entry)),
        _ => None,
    }).collect();
    assert_eq!(timed, vec![(1, 0, 120_000, Some(e0)), (1, 0, 120_000, Some(e1)), (1, 0, 150_000, None)]);
}

#[test]
fn hardness_tip_records_preserve_old_bytes_round_trip_repeated_ordinals_and_silence() {
    let mut old_rec = Recorder::default();
    old_rec.start("test").unwrap();
    let policy = Policy { config: Default::default(), transform: [1., 0., 0., 1., 0., 0.] };
    old_rec.begin(100, policy, || r#"{"stroke":11}"#.into());
    let plain = layer_core::StrokeInk { diameter: 24.0, flow: 0.7, color: [0.2, 0.4, 0.6, 1.0], secondary: [0.0; 4], tip: Default::default(), linked: Default::default() };
    let soft = layer_core::StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.15), ..plain };
    old_rec.ink(1, plain);
    let e_plain = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 110_000, ordinal: 0, elapsed_micros: 10_000, second: false, ink: plain };
    old_rec.timed_ink(1, 110_000, Some(e_plain));
    old_rec.timed_ink(1, 130_000, None);
    old_rec.end(false);
    old_rec.stop(StopReason::Manual);
    let old_records = read(old_rec.bytes().unwrap().as_slice()).unwrap();
    assert!(old_records.iter().any(|r| matches!(r, Record::Ink { ordinal: 1, ink, .. } if *ink == plain)));
    assert!(old_records.iter().any(|r| matches!(r, Record::TimedInk { ordinal: 1, silence_micros: 110_000, entry: Some(e), .. } if *e == e_plain)));
    assert!(old_records.iter().any(|r| matches!(r, Record::TimedInk { ordinal: 1, silence_micros: 130_000, entry: None, .. })));
    assert!(!old_records.iter().any(|r| matches!(r, Record::InkTip { .. } | Record::TimedInkTip { .. })));

    let mut mix_rec = Recorder::default();
    mix_rec.start("test").unwrap();
    mix_rec.begin(200, policy, || r#"{"stroke":12}"#.into());
    let e_soft0 = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: false, ink: soft };
    let e_soft1 = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: true, ink: soft };
    let e_ret = layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 140_000, ordinal: 2, elapsed_micros: 30_000, second: false, ink: plain };
    mix_rec.ink(1, plain);
    mix_rec.ink(2, soft);
    mix_rec.ink(3, plain);
    mix_rec.timed_ink(1, 120_000, Some(e_soft0));
    mix_rec.timed_ink(1, 120_000, Some(e_soft1));
    mix_rec.timed_ink(1, 130_000, None);
    mix_rec.timed_ink(1, 140_000, Some(e_ret));
    mix_rec.end(false);
    mix_rec.stop(StopReason::Manual);
    let mix_records = read(mix_rec.bytes().unwrap().as_slice()).unwrap();
    let mut restored_real = Vec::new();
    let mut restored_timed = Vec::new();
    let mut silences = Vec::new();
    for r in &mix_records {
        match r {
            Record::Ink { ordinal, ink, .. } => restored_real.push((*ordinal, *ink)),
            Record::InkTip { ordinal, ink, tip, .. } => restored_real.push((*ordinal, layer_core::StrokeInk { tip: *tip, ..*ink })),
            Record::TimedInk { ordinal, silence_micros, entry, .. } => {
                if let Some(e) = entry { restored_timed.push((*ordinal, *e)); }
                silences.push((*ordinal, *silence_micros));
            }
            Record::TimedInkTip { ordinal, silence_micros, entry, tip, .. } => {
                let mut e = *entry;
                e.ink.tip = *tip;
                restored_timed.push((*ordinal, e));
                silences.push((*ordinal, *silence_micros));
            }
            _ => {}
        }
    }
    assert_eq!(restored_real, vec![(1, plain), (2, soft), (3, plain)]);
    assert_eq!(restored_timed, vec![(1, e_soft0), (1, e_soft1), (1, e_ret)]);
    assert_eq!(silences, vec![(1, 120_000), (1, 120_000), (1, 130_000), (1, 140_000)]);
    assert_eq!(mix_records.iter().filter(|r| matches!(r, Record::InkTip { .. })).count(), 1);
    assert_eq!(mix_records.iter().filter(|r| matches!(r, Record::TimedInkTip { .. })).count(), 2);
}

#[test]
fn linked_tip_records_preserve_old_variants_and_round_trip_pairs() {
    let policy = Policy { config: Default::default(), transform: [1., 0., 0., 1., 0., 0.] };
    let plain = layer_core::StrokeInk {
        diameter: 24.0, flow: 0.7, color: [0.2, 0.4, 0.6, 1.0], secondary: [0.0; 4],
        tip: Default::default(), linked: Default::default(),
    };
    let main_only = layer_core::StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.2), ..plain };
    let child_only = layer_core::StrokeInk { linked: layer_core::StrokeInkTip::with_aspect(2.5), ..plain };
    let both = layer_core::StrokeInk {
        tip: layer_core::StrokeInkTip::with_angle(0.4),
        linked: layer_core::StrokeInkTip::with_angle(-0.8).merge(layer_core::StrokeInkTip::with_scatter(1, 0.6)),
        ..plain
    };
    let timed_child = layer_core::TimedInkChange {
        rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 10_000,
        second: true, ink: layer_core::StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.8), ..plain },
    };

    let mut old_rec = Recorder::default();
    old_rec.start("test").unwrap();
    old_rec.begin(100, policy, || r#"{"stroke":21}"#.into());
    old_rec.ink(1, plain);
    old_rec.ink(2, main_only);
    old_rec.end(false);
    old_rec.stop(StopReason::Manual);
    let old_records = read(old_rec.bytes().unwrap().as_slice()).unwrap();
    assert!(!old_records.iter().any(|r| matches!(r, Record::InkTips { .. })));

    let mut rec = Recorder::default();
    rec.start("test").unwrap();
    rec.begin(200, policy, || r#"{"stroke":22}"#.into());
    rec.ink(1, plain);
    rec.ink(2, main_only);
    rec.ink(3, child_only);
    rec.ink(4, both);
    rec.ink(5, main_only);
    rec.ink(6, plain);
    rec.timed_ink(1, 120_000, Some(timed_child));
    rec.end(false);
    rec.stop(StopReason::Manual);
    let records = read(rec.bytes().unwrap().as_slice()).unwrap();
    let mut restored_real = Vec::new();
    let mut restored_timed = Vec::new();
    for r in &records {
        match r {
            Record::Ink { ordinal, ink, .. } => restored_real.push((*ordinal, *ink)),
            Record::InkTip { ordinal, ink, tip, .. } => restored_real.push((*ordinal, layer_core::StrokeInk { tip: *tip, ..*ink })),
            Record::InkTips { ordinal, ink, tip, linked, .. } => restored_real.push((*ordinal, layer_core::StrokeInk { tip: *tip, linked: *linked, ..*ink })),
            Record::TimedInkTip { ordinal, entry, tip, .. } => {
                let mut e = *entry;
                e.ink.tip = *tip;
                restored_timed.push((*ordinal, e));
            }
            _ => {}
        }
    }
    assert_eq!(restored_real, vec![(1, plain), (2, main_only), (3, child_only), (4, both), (5, main_only), (6, plain)]);
    assert_eq!(restored_timed, vec![(1, timed_child)]);
    assert_eq!(records.iter().filter(|r| matches!(r, Record::Ink { .. })).count(), 2);
    assert_eq!(records.iter().filter(|r| matches!(r, Record::InkTip { .. })).count(), 2);
    assert_eq!(records.iter().filter(|r| matches!(r, Record::InkTips { .. })).count(), 2);
    assert_eq!(records.iter().filter(|r| matches!(r, Record::TimedInkTip { .. })).count(), 1);
}
