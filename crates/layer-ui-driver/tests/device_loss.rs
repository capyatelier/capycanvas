use layer_ui::{CommandId, UiAction};
use layer_ui_driver::headless::{HeadlessApp, HeadlessAppConfig};
use std::time::Duration;

fn stroke_box(headless: &HeadlessApp, center: [f32; 2]) -> Vec<u8> {
    let ([width, _], bgra) = headless.readback_canvas_bgra8().expect("a presented canvas frame");
    let [x, y] = center.map(|v| v as usize);
    (y - 24..y + 24).flat_map(|row| bgra[(row * width as usize + x - 96) * 4..(row * width as usize + x + 96) * 4].to_vec()).collect()
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2)).count()
}

#[test]
fn a_lost_gpu_device_rebuilds_the_canvas_and_its_ui_with_the_drawing_and_undo_intact() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).expect("launch headless app");
    let ready = headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    let area = ready.work_area_logical;
    let center = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let blank = stroke_box(&headless, center);
    headless.pen_stroke(&(0..=16).map(|i| ([center[0] - 80.0 + i as f32 * 10.0, center[1]], 0.8)).collect::<Vec<_>>(), 8);
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(15), || app.query_owner()
        .is_ok_and(|q| q.document_revision > ready.document_revision && q.frames_idle)), "the stroke settles");
    headless.wait_settled(Duration::from_secs(15)).expect("settled before the loss");
    let drawn = stroke_box(&headless, center);
    assert!(differing(&blank, &drawn) > 500, "the stroke shows on the canvas");

    let lost = app.shared.composed_chrome.gpu().expect("the canvas GPU is open").device;
    let presents = headless.canvas().presents();
    lost.destroy();
    lost.poll(wgpu::PollType::Poll).ok();
    assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.advance_frame();
        app.shared.composed_chrome.gpu().is_some_and(|gpu| gpu.device != lost)
            && headless.canvas().presents() > presents
            && app.query_owner().is_ok_and(|q| q.host_error.is_none() && q.frames_idle)
    }), "the canvas and its UI reopen on a new device: {:?}", app.query_owner().map(|q| q.host_error));
    headless.wait_settled(Duration::from_secs(15)).expect("settled after the loss");
    assert_eq!(differing(&drawn, &stroke_box(&headless, center)), 0, "the replacement canvas shows the drawing");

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
