use super::*;
use crate::wayland::Parent;
use layer_linux_common::render_thread::test_worker::{
    TestReply, TestWorker, command_channel, reply_channel,
};
use std::time::Duration;

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn pump_worker_window() {
    let context = gtk::glib::MainContext::default();
    while context.pending() {
        context.iteration(false);
    }
    std::thread::sleep(Duration::from_millis(5));
}

fn native_worker_window(
    id: &str,
) -> (
    crate::workspace::tests::NativeTestApp,
    gtk::ApplicationWindow,
    Parent,
    Arc<GtkWake>,
) {
    let app = crate::workspace::tests::native_test_app(id);
    let area = gtk::Picture::new();
    let window = gtk::ApplicationWindow::builder()
        .application(&*app)
        .child(&area)
        .default_width(320)
        .default_height(240)
        .build();
    window.present();
    while !window.is_mapped() {
        pump_worker_window();
    }
    let parent = crate::wayland::parent_from_gdk(&window.surface().unwrap()).unwrap();
    (app, window, parent, GtkWake::new(&area))
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_hdr_display_hint_before_first_frame() {
    let (_app, window, parent, wake) = native_worker_window("art.capycanvas.EarlyHdrDisplayHint");
    let (commands, receiver) = command_channel();
    let (reply, replies) = reply_channel();
    let worker = std::thread::spawn(move || {
        let mut worker = TestWorker::new(
            layer_linux_common::canvas::platform(),
            parent,
            wake,
            Arc::new(ChromeStatus::new(0)),
            layer_core::color::DocumentColor {
                depth: layer_core::color::SampleDepth::F16,
                ..Default::default()
            },
            &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )?;
        worker.set_display_headroom(4.);
        worker.update_hdr_view()?;
        worker.run(&receiver, &reply)
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !matches!(replies.try_recv(), Ok(TestReply::Initialized)) {
        assert!(
            !worker.is_finished(),
            "GPU owner stopped during initialization"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "GPU owner did not initialize"
        );
        pump_worker_window();
    }
    let idle_until = std::time::Instant::now() + Duration::from_millis(200);
    while std::time::Instant::now() < idle_until {
        pump_worker_window();
    }
    let sent = commands.stop();
    let result = worker.join();
    window.destroy();
    assert!(
        sent.is_ok(),
        "GPU owner failed while waiting for its first frame"
    );
    result
        .expect("GPU owner panicked before its first frame")
        .unwrap();
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_late_shader_failure_after_startup() {
    const CAUSE: &str = "late required compiler cause after startup";
    let (_app, window, parent, wake) = native_worker_window("art.capycanvas.LateShaderFailure");
    let (commands, receiver) = command_channel();
    let (reply, _replies) = reply_channel();
    let (prepared, ready) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || -> Result<(), String> {
        let mut worker = TestWorker::new(
            layer_linux_common::canvas::platform(),
            parent,
            wake,
            Arc::new(ChromeStatus::new(0)),
            Default::default(),
            &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )?;
        let document = layer_ui::new_drawing(
            32,
            24,
            &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )?;
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        worker
            .renderer_mut()
            .prepare_startup(&document, &brush, false)
            .map_err(error)?;
        worker.renderer_mut().finish_startup_catalog();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !worker.renderer_mut().poll_startup().map_err(error)?.complete {
            if std::time::Instant::now() >= deadline {
                return Err("Renderer startup did not complete".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        layer_render_wgpu::enqueue_compiler_failure(worker.renderer(), CAUSE)
            .recv_timeout(Duration::from_secs(5))
            .map_err(error)?;
        prepared.send(()).map_err(error)?;
        worker.run(&receiver, &reply)
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    let startup_complete = loop {
        if ready.try_recv().is_ok() {
            break true;
        }
        if worker.is_finished() || std::time::Instant::now() >= deadline {
            break false;
        }
        pump_worker_window();
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while startup_complete && !worker.is_finished() && std::time::Instant::now() < deadline {
        let _ = commands.finish_startup_catalog();
        pump_worker_window();
    }
    let failed_before_stop = worker.is_finished();
    let _ = commands.stop();
    let result = worker.join();
    window.destroy();
    assert!(startup_complete, "Startup preparation failed: {result:?}");
    assert!(
        failed_before_stop,
        "A completed startup must still poll late compiler failures"
    );
    let cause = result
        .expect("GPU owner panicked")
        .expect_err("GPU owner ignored the compiler failure");
    assert!(
        cause.contains(CAUSE),
        "GPU owner lost the recorded cause: {cause}"
    );
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_effect_validation_reply_wakes_its_canvas() {
    let (_app, window, parent, wake) = native_worker_window("art.capycanvas.EffectValidationWake");
    let (commands, receiver) = command_channel();
    let (reply, replies) = reply_channel();
    let (prepared, ready) = std::sync::mpsc::channel();
    let status = Arc::new(ChromeStatus::new(0));
    let worker_status = status.clone();
    let worker = std::thread::spawn(move || -> Result<(), String> {
        let mut worker = TestWorker::new(
            layer_linux_common::canvas::platform(),
            parent,
            wake,
            worker_status,
            Default::default(),
            &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )?;
        let document = layer_ui::new_drawing(
            32,
            24,
            &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )?;
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        worker
            .renderer_mut()
            .prepare_startup(&document, &brush, false)
            .map_err(error)?;
        worker.renderer_mut().finish_startup_catalog();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !worker.renderer_mut().poll_startup().map_err(error)?.complete {
            if std::time::Instant::now() >= deadline {
                return Err("Renderer startup did not complete".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        prepared.send(()).map_err(error)?;
        worker.run(&receiver, &reply)
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while ready.try_recv().is_err() {
        assert!(
            !worker.is_finished() && std::time::Instant::now() < deadline,
            "the worker prepares its startup"
        );
        pump_worker_window();
    }
    let (mut seen, mut since) = (status.wakes(), std::time::Instant::now());
    while since.elapsed() < Duration::from_secs(1) {
        assert!(
            std::time::Instant::now() < deadline,
            "the idle worker stops waking its canvas"
        );
        pump_worker_window();
        if status.wakes() != seen {
            (seen, since) = (status.wakes(), std::time::Instant::now());
        }
    }
    let program = layer_core::bundled_effect_catalog()
        .get("gaussian_blur")
        .expect("bundled blur")
        .program();
    commands
        .effect_validation(layer_render::EffectValidationRequest {
            request_id: 7,
            retained_programs: vec![program.clone()],
            programs: vec![program],
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let validated = loop {
        if let Ok(TestReply::EffectValidation(result)) = replies.try_recv() {
            break Some(result);
        }
        if worker.is_finished() || std::time::Instant::now() >= deadline {
            break None;
        }
        pump_worker_window();
    };
    let answered = std::time::Instant::now();
    while status.wakes() == seen && answered.elapsed() < Duration::from_secs(1) {
        pump_worker_window();
    }
    let woken = status.wakes() != seen;
    let _ = commands.stop();
    let result = worker.join();
    window.destroy();
    assert!(result.is_ok(), "GPU owner panicked");
    assert_eq!(
        validated.map(|result| result.request_id),
        Some(7),
        "the worker answers the validation request"
    );
    assert!(
        woken,
        "a validation reply must wake the canvas that waits for it"
    );
}
