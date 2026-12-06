use crate::protocol::{AppLauncher, wait_owner_quiet};
use layer_ui_owner::app::GpuApp;
use crate::remote_input::RemoteInput;
use crate::timing::{percentile, summarize_window_frames};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub fn assert_maximize_reaches_quiet(app: &GpuApp) {
    let deadline = Duration::from_secs(15);
    app.wait_configured(deadline).expect("initial configure");
    let launched = Instant::now();
    while app.target_rect(layer_ui_app::TargetQuery::LaunchCover).is_some() {
        assert!(launched.elapsed() < deadline, "the launch cover never revealed the workspace");
        std::thread::sleep(Duration::from_millis(2));
    }
    let before = app.ui_presents();
    let scene = app.shared.ui.presented_scene_seq();
    app.maximize();
    let start = Instant::now();
    while !app.layout().maximized || app.shared.ui.presented_scene_seq() <= scene {
        assert!(start.elapsed() < deadline, "maximized workspace frame was never presented");
        std::thread::sleep(Duration::from_millis(2));
    }
    let owner = wait_owner_quiet(app, deadline, Duration::from_millis(200)).expect("quiet after maximize");
    let interval = Duration::from_nanos(owner.frame_period_ns.max(1));
    let publications = || (app.ui_presents(), owner.stats.lock().unwrap().camera_publications.len());
    let mut ready = None;
    let settled = loop {
        let counters = publications();
        assert!(counters.0 - before <= 16, "maximize exceeded 16 UI presents");
        let current = app.query_owner().unwrap();
        if current.workspace_images_pending || !current.frames_idle {
            ready = None;
        } else {
            let (previous, since) = ready.get_or_insert((counters, Instant::now()));
            if *previous != counters {
                *previous = counters;
                *since = Instant::now();
            } else if since.elapsed() >= interval * 2 {
                break (counters, current.frames_rendered);
            }
        }
        assert!(start.elapsed() < deadline, "maximized workspace never finished presenting its images");
        std::thread::sleep(interval);
    };
    assert!(settled.0.0 > before, "maximize did not present");
    for _ in 0..16 {
        std::thread::sleep(interval);
        assert_eq!(publications(), settled.0, "workspace or canvas presented again without input");
        assert_eq!(app.query_owner().unwrap().frames_rendered, settled.1, "canvas rendered again without input");
    }
}

pub fn run_native_window_resize_presentations(launch_app: AppLauncher) {
    let output = PathBuf::from(std::env::var_os("LAYER_TEST_ARTIFACTS").expect("LAYER_TEST_ARTIFACTS"));
    std::fs::create_dir_all(&output).unwrap();

    let app = launch_app("art.capycanvas.WindowResizeGpu", [1100, 760]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    let ready_deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < ready_deadline {
        if let Ok(q) = app.query_owner()
            && q.startup_complete
            && q.frames_rendered > 0
            && q.workspace_ready
            && !q.workspace_busy
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(400));

    let mut input = RemoteInput::new().settle_ms(0).timeout_secs(30);
    input.ready();
    std::thread::sleep(Duration::from_millis(300));
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        input.perform(json!([{"wait_ms": 300}, {"capture": "before-composited"}]));
    }

    let layout = app.layout();
    let owner_init = app.query_owner().unwrap();
    let runtime = json!({
        "host": "gpu-wayland",
        "surface_scale": layout.scale,
        "refresh_hz": layout.refresh_hz,
        "logical_size": layout.logical_size(),
        "theme": std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into()),
        "camera": {
            "zoom": owner_init.camera_json["zoom"],
            "translation": owner_init.camera_json["translation"],
            "rotation": owner_init.camera_json["rotation"],
            "viewport": owner_init.camera_json["viewport"],
            "work_area": owner_init.camera_json["work_area"],
        },
        "work_area_logical": owner_init.work_area_logical,
    });
    std::fs::write(
        output.join("runtime-metadata.json"),
        serde_json::to_vec_pretty(&runtime).unwrap(),
    )
    .unwrap();
    eprintln!("runtime: {runtime}");

    let worker_stats = app.query_owner().unwrap().stats;
    let contacts = std::env::var("LAYER_NATIVE_RESIZE_CONTACTS")
        .map_or(3, |value| value.parse::<usize>().unwrap());
    assert!((1..=3).contains(&contacts));

    let mut reports = Vec::new();
    for repeat in 0..=contacts {
        app.clear_observed_pointer();
        input.perform(json!([{"point": [799.0, 499.0]}, {"point": [800.0, 500.0]}]));
        std::thread::sleep(Duration::from_millis(100));
        let local = app
            .observed_pointer()
            .expect("pointer inside private window");
        let origin = [800.0 - local[0], 500.0 - local[1]];
        let size = app.layout().logical_size();
        let corner = [
            origin[0] + size[0] as f32 - 1.0,
            origin[1] + size[1] as f32 - 1.0,
        ];
        input.perform(json!([{"point": corner}]));
        std::thread::sleep(Duration::from_millis(100));

        app.clear_window_frames();
        let reconfig_before = app.swapchain_reconfigures();
        {
            let mut stats = worker_stats.lock().unwrap();
            stats.cpu.clear();
            stats.frame_handler_cpu.clear();
            stats.presented.clear();
        }

        let mut events = vec![json!({"down": true})];
        let count = if repeat == 0 { 500 } else { 1500 };
        for i in 0..count {
            let phase = (i as f32 * 0.004) % 2.0;
            let triangle = if phase < 0.5 {
                phase * 2.0
            } else if phase < 1.5 {
                2.0 - phase * 2.0
            } else {
                phase * 2.0 - 4.0
            };
            events.push(json!({
                "point": [corner[0] + triangle * 80.0, corner[1] + triangle * 50.0]
            }));
        }
        events.push(json!({"down": false}));

        let step = input.perform(serde_json::to_value(events).unwrap());
        std::thread::sleep(Duration::from_millis(400));

        let reconfig_after = app.swapchain_reconfigures();
        let all_frames = app.window_frames();
        let trace: Value = serde_json::from_slice(
            &std::fs::read(input.dir.join(format!("trace-{step}.json"))).unwrap(),
        )
        .unwrap();
        let trace = trace.as_array().unwrap();
        let begin_ns = trace.first().unwrap()["ns"].as_u64().unwrap();
        let end_ns = trace.last().unwrap()["ns"].as_u64().unwrap();
        let begin_us = begin_ns / 1000;
        let end_us = end_ns / 1000;

        let mut last_size = size;
        let mut changed_frames = Vec::new();
        for f in &all_frames {
            if f.logical_size != last_size {
                last_size = f.logical_size;
                changed_frames.push(f.clone());
            }
        }

        let mut times_us: Vec<u64> = changed_frames
            .iter()
            .filter(|f| f.presented_ns >= begin_ns && f.presented_ns <= end_ns)
            .map(|f| f.presented_ns / 1000)
            .collect();
        times_us.sort_unstable();
        times_us.dedup();
        let gaps_ms: Vec<f64> = times_us
            .windows(2)
            .map(|pair| (pair[1] - pair[0]) as f64 / 1000.0)
            .collect();

        let width_range = [
            changed_frames
                .iter()
                .map(|f| f.logical_size[0])
                .min()
                .unwrap_or(size[0]),
            changed_frames
                .iter()
                .map(|f| f.logical_size[0])
                .max()
                .unwrap_or(size[0]),
        ];
        let height_range = [
            changed_frames
                .iter()
                .map(|f| f.logical_size[1])
                .min()
                .unwrap_or(size[1]),
            changed_frames
                .iter()
                .map(|f| f.logical_size[1])
                .max()
                .unwrap_or(size[1]),
        ];

        let summary = summarize_window_frames(&changed_frames);
        let paint_wall_ms: Vec<f64> = changed_frames
            .iter()
            .map(|f| f.frame_end_ns.saturating_sub(f.frame_start_ns) as f64 / 1_000_000.0)
            .collect();

        let stats = worker_stats.lock().unwrap();
        let canvas_presents: Vec<_> = stats
            .presented
            .iter()
            .filter(|row| row[3] == 1 && row[1] >= begin_ns && row[1] <= end_ns)
            .copied()
            .collect();
        drop(stats);

        let owner_after = app.query_owner().unwrap();
        let report = json!({
            "host": "gpu-wayland",
            "priming": repeat == 0,
            "repeat": repeat,
            "theme": std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into()),
            "camera": {
                "zoom": owner_after.camera_json["zoom"],
                "translation": owner_after.camera_json["translation"],
                "rotation": owner_after.camera_json["rotation"],
                "viewport": owner_after.camera_json["viewport"],
                "work_area": owner_after.camera_json["work_area"],
            },
            "work_area_logical": owner_after.work_area_logical,
            "begin_us": begin_us,
            "end_us": end_us,
            "contact_seconds": (end_us - begin_us) as f64 / 1e6,
            "input_moves": count,
            "changed_paint_frames": changed_frames.len(),
            "changed_completed_presentations": times_us.len(),
            "moving_hz": if times_us.len() > 1 {
                (times_us.len() - 1) as f64 * 1e6 / (times_us.last().unwrap() - times_us[0]) as f64
            } else {
                0.0
            },
            "full_contact_hz": times_us.len() as f64 * 1e6 / (end_us - begin_us) as f64,
            "gap_p99_ms": percentile(&gaps_ms, 0.99),
            "gap_max_ms": gaps_ms.iter().copied().reduce(f64::max),
            "paint_p50_ms": summary.compositor_total_p50_ms,
            "paint_p95_ms": summary.compositor_total_p95_ms,
            "paint_p99_ms": percentile(&paint_wall_ms, 0.99),
            "paint_cpu_p50_ms": summary.thread_cpu_p50_ms,
            "paint_cpu_p95_ms": summary.thread_cpu_p95_ms,
            "ui_build_p50_ms": summary.ui_build_p50_ms,
            "cpu_prepare_p50_ms": summary.cpu_prepare_p50_ms,
            "cpu_encode_p50_ms": summary.cpu_encode_p50_ms,
            "cpu_submit_p50_ms": summary.cpu_submit_p50_ms,
            "gpu_pass_p50_ms": summary.gpu_pass_p50_ms.unwrap_or(0.0),
            "gpu_pass_p95_ms": summary.gpu_pass_p95_ms.unwrap_or(0.0),
            "swapchain_reconfigures": reconfig_after.saturating_sub(reconfig_before),
            "buffer_allocs": summary.total_buffer_allocs,
            "canvas_presentations": canvas_presents.len(),
            "width_range": width_range,
            "height_range": height_range,
            "window_origin": origin,
            "initial_size": size,
            "surface_scale": app.layout().scale,
        });
        std::fs::write(
            output.join(format!("frames-{repeat}.json")),
            serde_json::to_vec_pretty(&changed_frames).unwrap(),
        )
        .unwrap();
        std::fs::copy(
            input.dir.join(format!("trace-{step}.json")),
            output.join(format!("inputs-{repeat}.json")),
        )
        .unwrap();
        eprintln!("{report}");
        reports.push(report);
        std::fs::write(
            output.join("summary.json"),
            serde_json::to_vec_pretty(&reports).unwrap(),
        )
        .unwrap();

        assert!(
            width_range[1].saturating_sub(width_range[0]) > 100
                && height_range[1].saturating_sub(height_range[0]) > 60,
            "native corner must resize outer window: {width_range:?} {height_range:?}"
        );
        assert!(
            times_us.len() > 20,
            "completed presentations while outer window changes"
        );

        app.set_logical_size([1100, 760]);
        std::thread::sleep(Duration::from_millis(400));
    }

    input.finish();
    app.close();
}
