use super::new_photo::{capture_ui, ready};
use super::*;
use layer_core::DefaultBrushPreset;

pub(super) fn screen(w: &Workspace, point: [f32; 2]) -> [f32; 2] {
    let m = state(w).camera.document_to_surface();
    let scale = w.area.scale_factor() as f32;
    let p = gtk::graphene::Point::new((m[0] * point[0] + m[2] * point[1] + m[4]) / scale, (m[1] * point[0] + m[3] * point[1] + m[5]) / scale);
    let p = w.area.compute_point(&w.window, &p).unwrap();
    [p.x(), p.y()]
}

fn displayed(w: &Workspace, points: &[[f32; 2]]) -> Vec<[u8; 3]> {
    let texture = crate::with_canvas_snapshot(w, || crate::snapshot_window(&w.window, 1.));
    let mut downloader = gtk::gdk::TextureDownloader::new(&texture);
    downloader.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    points.iter().map(|point| {
        let [x, y] = screen(w, *point);
        let offset = y as usize * stride + x as usize * 4;
        [bytes[offset], bytes[offset + 1], bytes[offset + 2]]
    }).collect()
}

fn pen_stroke(native: &mut RemoteInput, w: &Workspace, row: f32, width: f32) {
    pen_stroke_over(native, w, row, width, 0.0..1.0);
}

fn pen_stroke_over(native: &mut RemoteInput, w: &Workspace, row: f32, width: f32, span: std::ops::Range<f32>) {
    let samples = 48;
    let start = screen(w, [width * (0.08 + 0.84 * span.start), row + 40. * (span.start * std::f32::consts::TAU).sin()]);
    let mut events = vec![serde_json::json!({"pen": "move", "point": start}), serde_json::json!({"wait_ms": 120})];
    events.extend((0..=samples).flat_map(|i| {
        let t = span.start + (span.end - span.start) * i as f32 / samples as f32;
        let point = screen(w, [width * (0.08 + 0.84 * t), row + 40. * (t * std::f32::consts::TAU).sin()]);
        [serde_json::json!({"pen": if i == 0 { "down" } else { "move" }, "point": point, "pressure": 0.15 + 0.85 * (t * std::f32::consts::PI).sin()}),
            serde_json::json!({"wait_ms": if i == 0 { 40 } else { 12 }})]
    }));
    events.extend([serde_json::json!({"pen": "up"}), serde_json::json!({"pen": "leave"})]);
    native.perform(serde_json::Value::Array(events));
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_stamp_brushes_paint() {
    let app = native_test_app("art.capycanvas.StampBrushes");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(artifact_dir("../../artifacts/stamp-engine/stamp-brushes-gtk")));
    std::fs::create_dir_all(&output).unwrap();
    let mut native = RemoteInput::new().timeout_secs(60);
    native.ready();
    let size = [1200, 900];
    let project = new_drawing(size[0], size[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let w = Workspace::with_project(&app, Some((project, None)));
    w.window.maximize();
    w.window.present();
    ready(&w);
    w.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) });
    w.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
    ready(&w);
    until(|| w.window.is_active(), "the window is active, so the tablet reaches it");
    let brushes = [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Eraser, DefaultBrushPreset::Spray, DefaultBrushPreset::MultiplyGlaze,
        DefaultBrushPreset::Airbrush, DefaultBrushPreset::Marker, DefaultBrushPreset::DualTexture];
    let rows = brushes.len() as f32 + 1.;
    for (index, brush) in brushes.into_iter().enumerate() {
        w.dispatch(UiAction::SelectBrush { id: brush as u32 });
        w.dispatch(UiAction::SetBrushSize { value: 48. });
        ready(&w);
        let row = if brush == DefaultBrushPreset::Eraser { size[1] as f32 / rows } else { size[1] as f32 * (index as f32 + 1.) / rows };
        let before = super::editing_tools::raster(&w);
        eprintln!("stamp brush journey: {brush:?}");
        pen_stroke(&mut native, &w, row, size[0] as f32);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            pump(10);
            let current = super::editing_tools::raster(&w);
            if current != before && current.host_backed() { break; }
            if std::time::Instant::now() > deadline {
                capture_ui(&w, &output, &format!("uncommitted-{brush:?}.png"));
                panic!("{brush:?} did not commit: raster changed {}, host backed {}, stroke active {}", current != before, current.host_backed(),
                    ui_session(&w).engine().has_active_stroke());
            }
        }
        ready(&w);
        pump(200);
    }
    capture_ui(&w, &output, "stamp-brushes-fit.png");
    let painted = super::editing_tools::pixels(&super::editing_tools::raster(&w));
    w.dispatch(UiAction::Invoke { command: CommandId::Undo });
    ready(&w);
    assert_ne!(super::editing_tools::pixels(&super::editing_tools::raster(&w)), painted, "Undo removes the last stroke");
    w.dispatch(UiAction::Invoke { command: CommandId::Redo });
    ready(&w);
    assert_eq!(super::editing_tools::pixels(&super::editing_tools::raster(&w)), painted, "Redo restores it exactly");
    w.dispatch(UiAction::Invoke { command: CommandId::ActualPixels });
    ready(&w);
    pump(300);
    capture_ui(&w, &output, "stamp-brushes-100.png");
    w.window.close();
    pump(100);
    native.finish();
}

fn paint_and_wait(native: &mut RemoteInput, w: &Rc<Workspace>, output: &std::path::Path, brush: DefaultBrushPreset, size: [u32; 2]) {
    let before = super::editing_tools::raster(w);
    eprintln!("stamp brush journey: {brush:?}");
    pen_stroke(native, w, size[1] as f32 * 0.5, size[0] as f32);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        pump(10);
        let current = super::editing_tools::raster(w);
        if current != before && current.host_backed() && !ui_session(w).engine().has_active_stroke() { break; }
        if std::time::Instant::now() > deadline {
            capture_ui(w, output, &format!("uncommitted-large-{brush:?}.png"));
            panic!("{brush:?} did not commit");
        }
    }
    ready(w);
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_stamp_brushes_large() {
    let app = native_test_app("art.capycanvas.StampBrushesLarge");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(artifact_dir("../../artifacts/stamp-engine/stamp-brushes-gtk")));
    std::fs::create_dir_all(&output).unwrap();
    let mut native = RemoteInput::new().timeout_secs(90);
    native.ready();
    let size = [4248, 2832];
    let project = new_drawing(size[0], size[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    let w = Workspace::with_project(&app, Some((project, None)));
    w.window.maximize();
    w.window.present();
    ready(&w);
    w.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) });
    w.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
    ready(&w);
    until(|| w.window.is_active(), "the window is active, so the tablet reaches it");
    let path = |t: f32| [(size[0] as f32 * (0.08 + 0.84 * t)) as u32, (size[1] as f32 * 0.5 + 40. * (t * std::f32::consts::TAU).sin()) as u32];
    let alpha = |paint: &std::collections::BTreeMap<_, _>, t: f32| { let [x, y] = path(t); super::editing_tools::sample(paint, x, y)[3] };
    let samples = [0.15, 0.3, 0.5, 0.7, 0.85];
    for (brush, diameter) in [(DefaultBrushPreset::Paintbrush, 1024.), (DefaultBrushPreset::MultiplyGlaze, 1024.), (DefaultBrushPreset::Airbrush, 1024.),
        (DefaultBrushPreset::Marker, 1024.), (DefaultBrushPreset::DualTexture, 1024.)] {
        w.dispatch(UiAction::SelectBrush { id: brush as u32 });
        w.dispatch(UiAction::SetBrushSize { value: diameter });
        ready(&w);
        let blank = super::editing_tools::raster(&w);
        pen_stroke_over(&mut native, &w, size[1] as f32 * 0.5, size[0] as f32, 0.7..1.0);
        until(|| super::editing_tools::raster(&w) != blank || ui_session(&w).engine().has_active_stroke(), "the primer stroke reaches the canvas");
        w.dispatch(UiAction::Invoke { command: CommandId::Undo });
        ready(&w);
        paint_and_wait(&mut native, &w, &output, brush, size);
        let paint = super::editing_tools::pixels(&super::editing_tools::raster(&w));
        let missing = samples.iter().filter(|t| alpha(&paint, **t) == 0).collect::<Vec<_>>();
        if !missing.is_empty() { capture_ui(&w, &output, &format!("missing-{brush:?}.png")); }
        assert!(missing.is_empty(), "{brush:?} at {diameter} px left no paint at path positions {missing:?}");
        if brush == DefaultBrushPreset::Paintbrush {
            w.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 });
            w.dispatch(UiAction::SetBrushSize { value: 1024. });
            ready(&w);
            paint_and_wait(&mut native, &w, &output, DefaultBrushPreset::Eraser, size);
            let erased = super::editing_tools::pixels(&super::editing_tools::raster(&w));
            let kept = samples.iter().filter(|t| alpha(&erased, **t) > 8).collect::<Vec<_>>();
            if !kept.is_empty() { capture_ui(&w, &output, "missing-Eraser.png"); }
            assert!(kept.is_empty(), "Eraser at 1024 px left paint at path positions {kept:?}");
            let shown = displayed(&w, &samples.map(|t| path(t).map(|v| v as f32)));
            assert!(shown.iter().all(|rgb| rgb[0] > 200), "the canvas shows the erased paper: {shown:?}");
            let undone = std::time::Instant::now();
            w.dispatch(UiAction::Invoke { command: CommandId::Undo });
            ready(&w);
            let settled = undone.elapsed();
            let shown = displayed(&w, &samples.map(|t| path(t).map(|v| v as f32)));
            if shown.iter().any(|rgb| rgb[0] > 200) {
                capture_ui(&w, &output, "undo-Eraser-display.png");
                while displayed(&w, &samples.map(|t| path(t).map(|v| v as f32))).iter().any(|rgb| rgb[0] > 200) && undone.elapsed().as_secs() < 5 { pump(20); }
                panic!("the canvas showed the paint again {:?} after Undo of the Eraser stroke, though ready returned after {settled:?}", undone.elapsed());
            }
            let restored = super::editing_tools::pixels(&super::editing_tools::raster(&w));
            let lost = samples.iter().filter(|t| alpha(&restored, **t) == 0).collect::<Vec<_>>();
            if !lost.is_empty() { capture_ui(&w, &output, "undo-Eraser.png"); }
            assert!(lost.is_empty(), "Undo of the 1024 px Eraser stroke left the paint erased at path positions {lost:?}");
        }
        let id = state(&w).layers.iter().find(|layer| layer.selected && !layer.group && layer.has_thumbnail).expect("the paint layer").id;
        let center = super::workspace_header::preview_freshness::thumbnail_freshness_center(&super::place_source::wait_layer_thumbnail(&w, id));
        if center[3] < 16 { capture_ui(&w, &output, &format!("thumbnail-{brush:?}.png")); }
        assert!(center[3] >= 16, "the Layers thumbnail shows the {brush:?} stroke: {center:?}");
        capture_ui(&w, &output, &format!("large-{brush:?}.png"));
        w.dispatch(UiAction::Invoke { command: CommandId::Undo });
        ready(&w);
    }
    w.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 });
    w.dispatch(UiAction::SetBrushSize { value: 256. });
    ready(&w);
    let blank = super::editing_tools::raster(&w);
    pen_stroke_over(&mut native, &w, size[1] as f32 * 0.5, size[0] as f32, 0.7..1.0);
    until(|| super::editing_tools::raster(&w) != blank || ui_session(&w).engine().has_active_stroke(), "the primer stroke reaches the canvas");
    w.dispatch(UiAction::Invoke { command: CommandId::Undo });
    ready(&w);
    paint_and_wait(&mut native, &w, &output, DefaultBrushPreset::Spray, size);
    let paint = super::editing_tools::pixels(&super::editing_tools::raster(&w));
    let tiles = layer_core::raster::TILE_SIZE;
    let halves = [0, 1].map(|half| paint.iter().filter(|(key, bytes)| {
        let left = key.coordinate[0] * tiles < size[0] / 2;
        left == (half == 0) && bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0)
    }).count());
    capture_ui(&w, &output, "large-Spray.png");
    assert!(halves.iter().all(|count| *count > 0), "Spray at 256 px painted both halves of its path: {halves:?}");
    w.window.close();
    pump(100);
    native.finish();
}
