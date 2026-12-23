use super::*;
use layer_core::StrokeId;

const MINIMAL: BenchFlags = BenchFlags {
    detail: false,
    profile: false,
};
const DETAILED: BenchFlags = BenchFlags {
    detail: true,
    profile: false,
};

fn mark(stroke: u64, through_ns: u64) -> InkFrame {
    InkFrame {
        mark: Some(layer_render::InkMark {
            stroke: StrokeId(stroke),
            through_ns,
        }),
        ..InkFrame::default()
    }
}

fn rows(drain: &BenchDrain) -> Vec<Vec<String>> {
    drain
        .frames_csv
        .lines()
        .map(|line| line.split(',').map(str::to_owned).collect())
        .collect()
}

fn column(drain: &BenchDrain, name: &str) -> Vec<String> {
    let index = BENCH_FRAMES_HEADER
        .trim_end()
        .split(',')
        .position(|column| column == name)
        .unwrap();
    rows(drain)
        .into_iter()
        .map(|row| row[index].clone())
        .collect()
}

#[test]
fn a_present_names_the_stroke_whose_final_paint_it_carries_under_any_mark() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    for final_stroke in [None, Some(StrokeId(4))] {
        let ticket = recorder
            .begin(
                (1, 1),
                InkFrame {
                    final_stroke,
                    ..mark(5, 1_000)
                },
            )
            .unwrap();
        recorder.handed(ticket.id, true, 2);
    }
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&drain, "stroke"), ["5", "5"]);
    assert_eq!(column(&drain, "final_stroke"), ["", "4"]);
}

#[test]
fn every_row_has_the_schema_columns_and_unknown_values_stay_empty() {
    let recorder = FrameRecorder::idle();
    recorder.arm(3, 2, 4, MINIMAL);
    let ticket = recorder.begin((17, 2_000), mark(5, 1_000)).unwrap();
    recorder.handed(ticket.id, true, 2_000);
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(drain.frames_csv.lines().count(), 1, "{}", drain.frames_csv);
    assert_eq!(
        drain.frames_csv.lines().next().unwrap().split(',').count(),
        BENCH_FRAMES_HEADER.split(',').count()
    );
    assert_eq!(
        rows(&drain),
        [[
            "3",
            "2",
            &ticket.id.to_string(),
            "17",
            "presented",
            "5",
            "1000",
            "2000",
            "2000",
            "",
            "",
            "none",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "0",
            "",
            ""
        ]
        .map(str::to_owned)
        .to_vec()]
    );
    assert!(
        !drain.complete,
        "a present without its done time is incomplete"
    );
}

#[test]
fn failed_and_discarded_submissions_are_never_presents() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, MINIMAL);
    let handed = |ink, presented| {
        let ticket = recorder.begin((0, 0), ink).unwrap();
        recorder.handed(ticket.id, presented, 10);
        recorder.done(ticket.id, 20);
        ticket.id
    };
    handed(mark(1, 100), true);
    handed(mark(1, 200), false);
    let discarded = handed(mark(1, 200), true);
    recorder.discarded(discarded);
    handed(mark(1, 200), true);
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        column(&drain, "status"),
        ["presented", "failed", "discarded", "presented"]
    );
    assert_eq!(
        column(&drain, "ink_through_ns"),
        ["100", "200", "200", "200"]
    );
    assert!(drain.complete);
}

fn painted(stroke: u64, through_ns: u64, final_stroke: Option<u64>) -> InkFrame {
    InkFrame {
        canvas_update: true,
        final_stroke: final_stroke.map(StrokeId),
        ..mark(stroke, through_ns)
    }
}

fn publications(drain: &BenchDrain) -> Vec<(String, String, String)> {
    let [status, update, last] =
        ["status", "canvas_update", "final_stroke"].map(|name| column(drain, name));
    status
        .into_iter()
        .zip(update)
        .zip(last)
        .map(|((status, update), last)| (status, update, last))
        .collect()
}

#[test]
fn a_failed_handoff_publishes_its_paint_on_the_retry_that_shows_it() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    for (ink, presented) in [(painted(1, 100, Some(1)), false), (mark(1, 100), true)] {
        let id = recorder.begin((1, 0), ink).unwrap().id;
        recorder.handed(id, presented, 10);
        recorder.done(id, 20);
    }
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        publications(&drain),
        [("failed", "0", ""), ("presented", "1", "1")].map(|(a, b, c)| (
            a.into(),
            b.into(),
            c.into()
        ))
    );
    assert_eq!(column(&drain, "ink_through_ns"), ["100", "100"]);
}

#[test]
fn a_late_discard_publishes_its_paint_on_the_next_present_of_the_same_image() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    let discarded = recorder.begin((1, 0), painted(1, 100, Some(1))).unwrap().id;
    recorder.handed(discarded, true, 10);
    let next = recorder.begin((1, 0), mark(1, 100)).unwrap().id;
    recorder.discarded(discarded);
    recorder.handed(next, true, 30);
    for id in [discarded, next] {
        recorder.done(id, 40);
    }
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        publications(&drain),
        [("discarded", "0", ""), ("presented", "1", "1")].map(|(a, b, c)| (
            a.into(),
            b.into(),
            c.into()
        ))
    );
}

#[test]
fn a_deferred_image_with_an_older_final_never_replaces_a_newer_settlement() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, MINIMAL);
    recorder.settled(StrokeId(10), (3, 50));
    let deferred = recorder
        .begin((3, 60), painted(9, 100, Some(9)))
        .unwrap()
        .id;
    recorder.handed(deferred, true, 70);
    recorder.done(deferred, 80);
    recorder.shown(deferred, 85, Shown::Confirmed);
    let drain = recorder.drain(ShownSource::Wayland);
    assert_eq!(
        publications(&drain),
        [("settled", "0", ""), ("presented", "1", "10")].map(|(a, b, c)| (
            a.into(),
            b.into(),
            c.into()
        ))
    );
}

#[test]
fn an_unchanged_settlement_publishes_on_the_next_present_or_alone_at_the_drain() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, MINIMAL);
    recorder.settled(StrokeId(1), (3, 50));
    let next = recorder.begin((3, 60), mark(1, 100)).unwrap().id;
    recorder.handed(next, true, 70);
    recorder.done(next, 80);
    recorder.shown(next, 85, Shown::Confirmed);
    recorder.settled(StrokeId(2), (3, 90));
    let failed = recorder.begin((3, 95), painted(3, 200, None)).unwrap().id;
    recorder.handed(failed, false, 96);
    recorder.done(failed, 97);
    assert!(
        recorder.complete(ShownSource::Wayland),
        "a settlement owes no callback"
    );
    let drain = recorder.drain(ShownSource::Wayland);
    assert_eq!(
        publications(&drain),
        [
            ("settled", "0", ""),
            ("presented", "0", "1"),
            ("settled", "0", "2"),
            ("failed", "0", "")
        ]
        .map(|(a, b, c)| (a.into(), b.into(), c.into()))
    );
    assert_eq!(column(&drain, "submit_ns"), ["50", "60", "90", "95"]);
    assert_eq!(
        column(&drain, "shown_status"),
        ["none", "confirmed", "none", "none"]
    );
}

#[test]
fn an_unpainted_tail_is_its_own_row_and_never_moves_a_present_s_mark() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    recorder.frame_cpu(3, 1., 0.);
    recorder.unpainted(700, mark(1, 900).mark.unwrap(), (3, 950));
    let next = recorder.begin((3, 960), mark(1, 400)).unwrap().id;
    recorder.handed(next, true, 970);
    assert!(!recorder.complete(ShownSource::GpuDone));
    recorder.done(next, 980);
    assert!(recorder.complete(ShownSource::GpuDone));
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&drain, "status"), ["unpainted", "presented"]);
    assert_eq!(column(&drain, "stroke"), ["1", "1"]);
    assert_eq!(column(&drain, "ink_through_ns"), ["900", "400"]);
    assert_eq!(column(&drain, "ink_from_ns"), ["700", ""]);
    assert_eq!(column(&drain, "owner_ms"), ["", "1.000"]);
}

#[test]
fn a_present_takes_the_cpu_of_every_draw_it_shows_once() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, MINIMAL);
    for (frame, owner_ms) in [(4, 1.), (5, 2.), (6, 4.)] {
        recorder.frame_cpu(frame, owner_ms, 0.);
    }
    for draw in [4, 6, 6] {
        let id = recorder.begin((draw, 0), InkFrame::default()).unwrap().id;
        recorder.handed(id, true, 1);
    }
    recorder.settled(StrokeId(1), (6, 2));
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&drain, "owner_ms"), ["1.000", "6.000", "", ""]);
}

#[test]
fn shown_and_done_times_stay_in_their_own_columns() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    let ids: Vec<u64> = (0..3)
        .map(|_| recorder.begin((0, 0), InkFrame::default()).unwrap().id)
        .collect();
    for (id, shown) in ids
        .iter()
        .zip([Shown::Confirmed, Shown::Inferred, Shown::None])
    {
        recorder.handed(*id, true, 1);
        recorder.done(*id, 50 + id);
        if shown != Shown::None {
            recorder.shown(*id, 90 + id, shown);
        }
    }
    recorder.done(ids[0], 999);
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        column(&drain, "gpu_done_ns"),
        ids.iter()
            .map(|id| (50 + id).to_string())
            .collect::<Vec<_>>(),
        "the first done time is kept"
    );
    assert_eq!(
        column(&drain, "shown_ns"),
        [
            (90 + ids[0]).to_string(),
            (90 + ids[1]).to_string(),
            String::new()
        ]
    );
    assert_eq!(
        column(&drain, "shown_status"),
        ["confirmed", "inferred", "none"]
    );
    assert_eq!(column(&drain, "stroke"), ["0", "0", "0"]);
}

#[test]
fn a_late_done_callback_after_the_drain_never_reaches_the_next_run() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    let late = recorder.begin((0, 0), mark(1, 100)).unwrap().id;
    recorder.handed(late, true, 10);
    let first = recorder.drain(ShownSource::GpuDone);
    assert!(!first.complete);
    recorder.arm(2, 1, 4, MINIMAL);
    recorder.done(late, 30);
    recorder.shown(late, 40, Shown::Confirmed);
    recorder.discarded(late);
    let next = recorder.begin((0, 0), mark(1, 200)).unwrap().id;
    assert!(next > late, "present ids never repeat across runs");
    recorder.handed(next, true, 50);
    recorder.done(next, 60);
    let second = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&second, "present_id"), [next.to_string()]);
    assert_eq!(
        (column(&second, "status"), column(&second, "gpu_done_ns")),
        (vec!["presented".to_owned()], vec!["60".to_owned()])
    );
    assert!(second.complete);
    recorder.done(next, 70);
    assert!(
        recorder.begin((0, 0), InkFrame::default()).is_none(),
        "a drained recorder records nothing until it is armed"
    );
}

#[test]
fn a_full_buffer_marks_overflow_and_drops_later_presents() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 2, MINIMAL);
    assert!(
        recorder.begin((0, 0), InkFrame::default()).is_some()
            && recorder.begin((0, 0), InkFrame::default()).is_some()
    );
    assert!(recorder.begin((0, 0), InkFrame::default()).is_none());
    let drain = recorder.drain(ShownSource::GpuDone);
    assert!(drain.overflow);
    assert_eq!(rows(&drain).len(), 2);
}

#[test]
fn the_detailed_arm_writes_work_per_present_from_its_levels() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, DETAILED);
    let counters = |dabs, paint_pages| layer_render_wgpu::WorkCounters {
        dabs,
        passes: dabs / 2,
        composited_pixels: dabs * 10,
        tile_misses: 1,
        paint_pages,
        preview_pages: 2,
        resident_pages: paint_pages + 2,
    };
    for (dabs, pages) in [(10, 3), (16, 4)] {
        recorder.work_before(|| counters(4, 1));
        let ticket = recorder.begin((0, 0), InkFrame::default()).unwrap();
        assert!(ticket.detail);
        recorder.work(ticket.id, counters(dabs, pages), 1);
    }
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        column(&drain, "dabs"),
        ["6", "6"],
        "the first present counts from the arm"
    );
    assert_eq!(column(&drain, "composited_px"), ["60", "60"]);
    assert_eq!(column(&drain, "passes"), ["3", "3"]);
    assert_eq!(column(&drain, "tile_misses"), ["0", "0"]);
    assert_eq!(column(&drain, "paint_pages"), ["3", "4"]);
    assert_eq!(column(&drain, "resident_pages"), ["5", "6"]);
}

#[test]
fn each_present_carries_the_cpu_of_the_frame_that_produced_it_and_its_gpu_time() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, DETAILED);
    recorder.frame_cpu(4, 2.0, 1.25);
    recorder.frame_cpu(5, 3.0, 2.5);
    let ids: Vec<_> = [4, 4, 5, 6]
        .map(|frame| recorder.begin((frame, 0), InkFrame::default()).unwrap().id)
        .into();
    for (id, render_ms) in ids.iter().zip([0.5, 0.25, 1.5, 2.0]) {
        recorder.handed(*id, true, 10);
        recorder.done(*id, 20);
        recorder.render_cpu(*id, Some(render_ms), *id != ids[3]);
    }
    recorder.gpu(ids[0], Some(0.75));
    recorder.gpu(ids[1], None);
    assert!(
        !recorder.complete(ShownSource::GpuDone),
        "a drain waits for the GPU time it asked for"
    );
    recorder.gpu(ids[2], Some(1.0));
    assert!(recorder.complete(ShownSource::GpuDone));
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&drain, "owner_ms"), ["2.000", "", "3.000", ""]);
    assert_eq!(column(&drain, "engine_ms"), ["1.250", "", "2.500", ""]);
    assert_eq!(
        column(&drain, "render_cpu_ms"),
        ["0.500", "0.250", "1.500", "2.000"]
    );
    assert_eq!(column(&drain, "gpu_ms"), ["0.750", "", "1.000", ""]);
}

#[test]
fn a_profiled_present_lists_the_gpu_phases_of_its_submission() {
    let recorder = FrameRecorder::idle();
    let sample = |submission, phase, elapsed_ns| PhaseSample {
        submission,
        phase,
        elapsed_ns,
    };
    recorder.arm(1, 1, 4, DETAILED);
    let early = recorder.begin((1, 0), InkFrame::default()).unwrap().id;
    recorder.work(early, Default::default(), 3);
    recorder.phases(&[sample(3, 0, 1_000_000)]);
    assert_eq!(
        column(&recorder.drain(ShownSource::GpuDone), "phases"),
        [""],
        "phases stay off unless the run profiles"
    );
    recorder.arm(
        1,
        1,
        4,
        BenchFlags {
            detail: true,
            profile: true,
        },
    );
    let [first, second] = [7, 8].map(|submission| {
        let id = recorder.begin((1, 0), InkFrame::default()).unwrap().id;
        recorder.work(id, Default::default(), submission);
        id
    });
    recorder.phases(&[
        sample(7, 0, 1_500_000),
        sample(7, 2, 250_000),
        sample(7, 0, 500_000),
        sample(9, 1, 1),
    ]);
    recorder.phases(&[sample(8, 16, 2_000_000)]);
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(rows(&drain).len(), 2, "presents {first} and {second}");
    assert_eq!(
        column(&drain, "phases"),
        ["paint=2.000;composition=0.250", "liquify_map=2.000"]
    );
}

#[test]
fn latency_trace_dumps_windows_bench_csv_schema_from_the_ink_mark() {
    let dir = std::env::temp_dir().join(format!("capy-latency-trace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let trace = FrameRecorder::latency_trace();
    trace.record_input(10, 1_000_000, 1_050_000, 1);
    trace.record_input(11, 2_000_000, 2_050_000, 2);
    trace.record_input(12, 4_000_000, 4_050_000, 2);
    trace.record_input(13, 5_000_000, 5_050_000, 3);
    trace.record_input(14, 9_000_000, 9_050_000, 1);
    for (ink, presented, at) in [
        (mark(1, 2_000_000), true, 3_000_000),
        (mark(1, 4_000_000), false, 5_000_000),
        (mark(1, 4_000_000), true, 6_000_000),
        (mark(1, 4_000_000), true, 7_000_000),
        (mark(2, 9_000_000), true, 10_000_000),
    ] {
        let ticket = trace.begin((0, 0), ink).unwrap();
        trace.handed(ticket.id, presented, at);
    }
    trace.dump(&dir, "latency-42-99").unwrap();

    let read =
        |name: &str| std::fs::read_to_string(dir.join(format!("latency-42-99-{name}"))).unwrap();
    assert!(read("input.csv").starts_with(
        "sequence,sample_ns,arrival_ns,phase\n10,1000000,1050000,1\n11,2000000,2050000,2\n"
    ));
    assert_eq!(
        read("consumed.csv"),
        "sequence,frame\n10,1\n11,1\n12,2\n14,4\n",
        "the failed handoff and the lift get no frame"
    );
    let frames = read("frames.csv");
    assert!(frames.starts_with(
        "frame,acquire_start_ns,acquired_ns,render_start_ns,render_end_ns,last_present,"
    ));
    assert!(
        frames.contains("\n1,0,0,0,3000000,1,")
            && frames.contains("\n2,0,0,0,6000000,2,")
            && frames.contains("\n4,0,0,0,10000000,4,")
    );
    assert_eq!(frames.lines().count(), 5);
    assert!(read("presentations.csv").contains("\n2,0,0,0,6000000,2,"));
    assert_eq!(
        read("status.json"),
        r#"{"overflow":false,"predicted_points":0}"#
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sample_the_stroke_never_drew_gets_no_frame_from_the_next_stroke() {
    let dir = std::env::temp_dir().join(format!("capy-latency-undrawn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let trace = FrameRecorder::latency_trace();
    trace.record_input(1, 1_000, 0, 1);
    trace.record_input(2, 2_000, 0, 2);
    trace.record_input(3, 3_000, 0, 1);
    let ticket = trace.begin((0, 0), mark(1, 1_000)).unwrap();
    trace.handed(ticket.id, true, 5_000);
    let ticket = trace.begin((0, 0), mark(2, 3_000)).unwrap();
    trace.handed(ticket.id, true, 6_000);
    trace.dump(&dir, "latency-1-1").unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("latency-1-1-consumed.csv")).unwrap(),
        "sequence,frame\n1,1\n3,2\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_frame_clock_routes_done_shown_and_discarded_callbacks_to_their_present() {
    use crate::{
        frame_clock::FrameClock,
        pacing::{FrameAim, FrameFeedback},
    };
    let clock = FrameClock::default();
    let recorder = Arc::new(FrameRecorder::idle());
    clock.set_recorder(Some(recorder.clone()));
    recorder.arm(1, 1, 4, MINIMAL);
    let feedback = |present_id| FrameFeedback {
        present_id,
        ..FrameFeedback::new(FrameAim::default())
    };
    let ids: Vec<u64> = (0..4)
        .map(|_| {
            let id = recorder.begin((0, 0), mark(1, 10)).unwrap().id;
            recorder.handed(id, true, 20);
            clock.gpu_done(id, 30);
            id
        })
        .collect();
    clock.presented(40, 16_666_667, &feedback(ids[0]));
    clock.inferred_presentation(50, 16_666_667, &feedback(ids[1]));
    clock.reported(0, 60, 16_666_667, &feedback(ids[2]));
    clock.discarded(&feedback(ids[3]));
    clock.presented(70, 16_666_667, &feedback(0));
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        column(&drain, "status"),
        ["presented", "presented", "discarded", "discarded"]
    );
    assert_eq!(
        column(&drain, "shown_status"),
        ["confirmed", "inferred", "none", "none"]
    );
    assert_eq!(column(&drain, "shown_ns"), ["40", "50", "", ""]);
    assert!(drain.complete);
}

#[test]
fn a_drawable_reported_without_a_display_time_hands_its_ink_to_the_next_shown_present() {
    use crate::{
        frame_clock::FrameClock,
        pacing::{FrameAim, FrameFeedback},
    };
    let clock = FrameClock::default();
    let recorder = Arc::new(FrameRecorder::idle());
    clock.set_recorder(Some(recorder.clone()));
    recorder.arm(1, 1, 4, MINIMAL);
    let feedback = |present_id| FrameFeedback {
        present_id,
        ..FrameFeedback::new(FrameAim::default())
    };
    let dropped = recorder.begin((1, 0), painted(1, 10, Some(1))).unwrap().id;
    recorder.handed(dropped, true, 20);
    clock.gpu_done(dropped, 30);
    let shown = recorder.begin((2, 35), mark(1, 12)).unwrap().id;
    recorder.handed(shown, true, 40);
    clock.gpu_done(shown, 45);
    clock.reported(0, 50, 16_666_667, &feedback(dropped));
    clock.reported(60, 61, 16_666_667, &feedback(shown));
    let drain = recorder.drain(ShownSource::Presented);
    assert!(drain.complete, "{}", drain.frames_csv);
    assert_eq!(
        publications(&drain),
        [("discarded", "0", ""), ("presented", "1", "1")].map(|(a, b, c)| (
            a.into(),
            b.into(),
            c.into()
        ))
    );
    assert_eq!(column(&drain, "ink_through_ns"), ["10", "12"]);
}

#[test]
fn a_done_callback_between_submit_and_handoff_keeps_both_times() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    let ticket = recorder.begin((1, 100), mark(1, 50)).unwrap();
    recorder.done(ticket.id, 150);
    recorder.handed(ticket.id, true, 200);
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(
        ["status", "submit_ns", "gpu_done_ns", "handoff_ns"]
            .map(|name| column(&drain, name)[0].clone()),
        ["presented", "100", "150", "200"]
    );
    assert!(drain.complete);
}

#[test]
fn presents_without_a_new_draw_never_take_another_draw_s_cpu() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 8, MINIMAL);
    recorder.frame_cpu(4, 3., 1.);
    recorder.frame_cpu(4, 9., 9.);
    recorder.frame_cpu(5, 2., 1.);
    for draw in [4, 4, 4, 5] {
        let id = recorder.begin((draw, 0), InkFrame::default()).unwrap().id;
        recorder.handed(id, true, 1);
    }
    let drain = recorder.drain(ShownSource::GpuDone);
    assert_eq!(column(&drain, "frame"), ["4", "4", "4", "5"]);
    assert_eq!(
        column(&drain, "owner_ms"),
        ["3.000", "", "", "2.000"],
        "each draw's cost goes to its first present, once"
    );
}

#[test]
fn a_late_discard_after_the_drain_is_reported_missing_and_never_reaches_the_next_run() {
    let recorder = FrameRecorder::idle();
    recorder.arm(1, 1, 4, MINIMAL);
    let late = recorder.begin((1, 0), mark(1, 100)).unwrap().id;
    recorder.handed(late, true, 10);
    recorder.done(late, 20);
    assert!(recorder.complete(ShownSource::GpuDone));
    assert!(
        !recorder.complete(ShownSource::Wayland),
        "a compositor that confirms each present still owes this one"
    );
    let first = recorder.drain(ShownSource::Wayland);
    assert!(!first.complete);
    assert_eq!(column(&first, "shown_status"), ["missing"]);
    recorder.arm(1, 2, 4, MINIMAL);
    let next = recorder.begin((2, 0), mark(1, 200)).unwrap().id;
    recorder.discarded(late);
    recorder.handed(next, true, 30);
    recorder.done(next, 40);
    recorder.shown(next, 50, Shown::Confirmed);
    let second = recorder.drain(ShownSource::Wayland);
    assert!(second.complete);
    assert_eq!(column(&second, "status"), ["presented"]);
}

#[test]
fn a_profiled_present_takes_every_phase_since_the_previous_present_once() {
    let recorder = FrameRecorder::idle();
    recorder.arm(
        1,
        1,
        4,
        BenchFlags {
            detail: true,
            profile: true,
        },
    );
    let sample = |submission, elapsed_ns| PhaseSample {
        submission,
        phase: 0,
        elapsed_ns,
    };
    recorder.phases(&[
        sample(1, 1_000_000),
        sample(2, 2_000_000),
        sample(3, 4_000_000),
    ]);
    for submission in [2, 2, 3] {
        let id = recorder
            .begin((submission, 0), InkFrame::default())
            .unwrap()
            .id;
        recorder.work(id, Default::default(), submission);
    }
    let phase = layer_render_wgpu::gpu_phase_name(0);
    assert_eq!(
        column(&recorder.drain(ShownSource::GpuDone), "phases"),
        [
            format!("{phase}=3.000"),
            String::new(),
            format!("{phase}=4.000")
        ],
        "coalesced submissions are summed and a re-present repeats nothing"
    );
}

#[test]
fn the_windows_trace_skips_a_contact_that_was_never_shown_and_keeps_the_next() {
    let dir = std::env::temp_dir().join(format!("capy-adjacent-contacts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let trace = FrameRecorder::latency_trace();
    for (sequence, sample_ns, phase) in [
        (1, 1_000, 1),
        (2, 2_000, 2),
        (3, 3_000, 2),
        (4, 10_000, 1),
        (5, 11_000, 2),
        (6, 12_000, 2),
    ] {
        trace.record_input(sequence, sample_ns, sample_ns, phase);
    }
    for (through_ns, at) in [(10_000, 15_000), (12_000, 16_000)] {
        let ticket = trace.begin((0, 0), mark(2, through_ns)).unwrap();
        trace.handed(ticket.id, true, at);
    }
    trace.dump(&dir, "latency-2-2").unwrap();
    let consumed = std::fs::read_to_string(dir.join("latency-2-2-consumed.csv")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(consumed, "sequence,frame\n4,1\n5,2\n6,2\n");
}
