use layer_ui::{CommandId, CustomizationAction, Panel, UiAction};
use layer_ui_app::TargetQuery;
use layer_ui_driver::headless::{HeadlessApp, HeadlessAppConfig};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static SERIAL: Mutex<()> = Mutex::new(());

fn read_box(bgra: &[u8], width: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<u8> {
    (y0..y1).flat_map(|row| bgra[(row * width + x0) * 4..(row * width + x1) * 4].to_vec()).collect()
}

fn stroke_box(headless: &HeadlessApp, center: [f32; 2]) -> Vec<u8> {
    let ([width, _], bgra) = headless.readback_canvas_bgra8().expect("a presented canvas frame");
    let [x, y] = center.map(|v| v as usize);
    read_box(&bgra, width as usize, x - 96, y - 24, x + 96, y + 24)
}

fn rect_box(headless: &HeadlessApp, rect: [f32; 4]) -> Vec<u8> {
    let ([width, height], bgra) = headless.readback_composed_bgra8().expect("a presented composed frame");
    let x0 = (rect[0].floor().max(0.0) as usize).min(width as usize);
    let y0 = (rect[1].floor().max(0.0) as usize).min(height as usize);
    let x1 = ((rect[0] + rect[2]).ceil().max(0.0) as usize).min(width as usize);
    let y1 = ((rect[1] + rect[3]).ceil().max(0.0) as usize).min(height as usize);
    read_box(&bgra, width as usize, x0, y0, x1, y1)
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2)).count()
}

fn watch_replacement(chrome: &Arc<ctk_render::ComposedChrome>, lost: layer_host::DeviceWatch) -> std::thread::JoinHandle<Option<bool>> {
    let chrome = Arc::clone(chrome);
    std::thread::spawn(move || {
        let (report, released) = std::sync::mpsc::channel();
        let opened: Arc<dyn ctk_render::PresentChrome> = Arc::new(move || { let _ = report.send(lost.wait_released()); });
        let deadline = Instant::now() + Duration::from_secs(20);
        while !matches!(chrome.canvas_gpu(&opened), Ok(None)) {
            if Instant::now() > deadline { return None; }
            std::thread::sleep(Duration::from_millis(1));
        }
        released.recv_timeout(Duration::from_secs(20)).ok()
    })
}

fn verify_device_loss(open_drawer: bool) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).expect("launch headless app");
    let ready = headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    if open_drawer {
        let layout = app.shared.model.snapshot.load_full().as_ref().clone().unwrap().layout.workspace.layout.clone();
        let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
        for action in [
            CustomizationAction::SetColumnDrawers { column, drawers: true },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] {
            app.dispatch(UiAction::Customize { action }).unwrap();
        }
        headless.wait_settled(Duration::from_secs(15)).expect("collapsed column settled");
    }
    let area = app.query_inventory().map(|inv| inv.work_area.map(f64::from)).unwrap_or(ready.work_area_logical);
    let center = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let blank = stroke_box(&headless, center);
    let before_rev = app.query_owner().unwrap().document_revision;
    headless.pen_stroke(&(0..=16).map(|i| ([center[0] - 80.0 + i as f32 * 10.0, center[1]], 0.8)).collect::<Vec<_>>(), 8);
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(15), || app.query_owner()
        .is_ok_and(|q| q.document_revision > before_rev && q.frames_idle)), "the stroke settles");
    headless.wait_settled(Duration::from_secs(15)).expect("settled before the loss");
    let drawn = stroke_box(&headless, center);
    assert!(differing(&blank, &drawn) > 500, "the stroke shows on the canvas");

    let drawer_before = open_drawer.then(|| {
        let icon = app.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("collapsed Layers icon");
        headless.pointer_click([icon[0] + icon[2] * 0.5, icon[1] + icon[3] * 0.5]);
        headless.wait_settled(Duration::from_secs(15)).expect("drawer open settled");
        let tab = app.target_rect(TargetQuery::Tab(Panel::Layers)).expect("Layers drawer open before loss");
        assert!(app.shared.composed_chrome.latest().is_some_and(|f| !f.elevated.is_empty()), "open drawer uses an elevated split");
        assert!(app.shared.composed_chrome.elevated_bytes() > 0, "open drawer allocates elevated chrome textures");
        (tab, rect_box(&headless, tab))
    });

    let lost = app.shared.composed_chrome.gpu().expect("the canvas GPU is open").device;
    let released = watch_replacement(&app.shared.composed_chrome, layer_host::DeviceWatch::for_device(&lost));
    let presents = headless.canvas().presents();
    headless.canvas().take_last_frame();
    lost.destroy();
    lost.poll(wgpu::PollType::Poll).ok();
    drop(lost);
    assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.advance_frame();
        released.is_finished()
            && headless.canvas().presents() > presents
            && app.query_owner().is_ok_and(|q| q.host_error.is_none() && q.frames_idle)
    }), "the canvas and its UI reopen on a new device: {:?}", app.query_owner().map(|q| q.host_error));
    assert_eq!(released.join().unwrap(), Some(true), "nothing holds the lost device when its replacement opens");
    headless.wait_settled(Duration::from_secs(15)).expect("settled after the loss");
    assert_eq!(differing(&drawn, &stroke_box(&headless, center)), 0, "the replacement canvas shows the drawing");
    if let Some((tab_before, pixels_before)) = drawer_before {
        let tab_after = app.target_rect(TargetQuery::Tab(Panel::Layers)).expect("Layers drawer still open after loss");
        assert_eq!(tab_after, tab_before, "drawer tab keeps its bounds after loss");
        assert!(app.shared.composed_chrome.latest().is_some_and(|f| !f.elevated.is_empty()), "elevated split returns on the replacement device");
        assert!(app.shared.composed_chrome.elevated_bytes() > 0, "replacement device holds elevated chrome textures");
        assert_eq!(differing(&pixels_before, &rect_box(&headless, tab_after)), 0, "elevated drawer shows after the loss");
    }

    let drawn_revision = app.query_owner().unwrap().document_revision;
    app.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(15), || {
        headless.advance_frame();
        app.query_owner().is_ok_and(|q| q.document_revision != drawn_revision && q.frames_idle && q.host_error.is_none())
    }), "Undo still works after the loss");
    headless.wait_settled(Duration::from_secs(15)).expect("settled after Undo");
    assert_eq!(differing(&blank, &stroke_box(&headless, center)), 0, "Undo removes the stroke drawn before the loss");
    headless.close();
}

#[test]
fn a_device_lost_with_a_second_drawing_open_is_let_go_before_the_next_one_opens() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let directory = std::env::temp_dir().join(format!("capy-device-loss-{}", std::process::id()));
    let roots = layer_ui_owner::StorageRoots::within(&directory);
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900]).with_storage_roots(roots)).expect("launch headless app");
    let app = headless.app();
    headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("a drawing opened from the gallery");
    app.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Navigator, visible: true } }).unwrap();
    headless.wait_settled(Duration::from_secs(15)).expect("the first drawing shows its navigator");
    let second = layer_ui::new_drawing(900, 700, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    app.open_project(second).expect("a second drawing opens beside the first");
    let area = headless.wait_settled(Duration::from_secs(15)).expect("settled").work_area_logical.map(|v| v as f32);
    app.dispatch(UiAction::SetBrushSize { value: 600.0 }).unwrap();
    headless.wait_settled(Duration::from_secs(15)).expect("settled before the stroke");
    headless.pen_stroke(&(0..=16).map(|i| ([area[0] + area[2] * (0.2 + i as f32 * 0.03), area[1] + area[3] * 0.5], 1.0)).collect::<Vec<_>>(), 1);
    let lost = app.shared.composed_chrome.gpu().expect("the canvas GPU is open").device;
    let released = watch_replacement(&app.shared.composed_chrome, layer_host::DeviceWatch::for_device(&lost));
    lost.destroy();
    drop(lost);
    assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.canvas().take_last_frame();
        headless.advance_frame();
        released.is_finished() && app.query_owner().is_ok_and(|q| q.host_error.is_none() && q.frames_idle)
    }), "the canvas reopens on a new device: {:?}", app.query_owner().map(|q| q.host_error));
    assert_eq!(released.join().unwrap(), Some(true), "nothing holds the lost device when its replacement opens");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_lost_gpu_device_rebuilds_the_canvas_and_its_ui_with_the_drawing_and_undo_intact() {
    verify_device_loss(false);
}

#[test]
fn a_lost_gpu_device_rebuilds_an_active_elevated_split_with_the_drawing_and_undo_intact() {
    verify_device_loss(true);
}
