#![cfg(target_arch = "wasm32")]
use ctk_web::{FrameLoopHost, now_ns};
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::render_thread::{RenderWorker, WakeHost};
use layer_canvas_host::surface::{Geometry, OutputScale};
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_ui::{CommandId, LayerCanvasTool, UiAction};
use ctk_loop::LoopHost;
use layer_web_gpu::canvas::{WebCanvasParent, install_raster_workers, platform};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

const EXTENT: u32 = 256;

struct Wake;

impl WakeHost for Wake {
    fn wake_canvas(&self) {}
    fn chrome_ready(&self, _owner: u64) {}
    fn brush_stamp(&self, _owner: u64) {}
    fn request_parent_commit(&self) {}
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) {
        wasm_bindgen_futures::spawn_local(async move { work() });
    }
}

async fn sleep(milliseconds: f64) {
    let delay = js_sys::Promise::new(&mut |resolve, _| {
        web_sys::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds as i32).unwrap();
    });
    let _ = wasm_bindgen_futures::JsFuture::from(delay).await;
}

fn js(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

type Session = layer_ui::UiSession<RenderWorker>;

async fn settle(session: &mut Session, until: impl Fn(&mut Session) -> bool) -> Result<(), JsValue> {
    let deadline = now_ns() + 30_000_000_000;
    while !until(session) {
        if now_ns() > deadline {
            return Err(js("The canvas did not settle within 30 s"));
        }
        session.renderer_mut().ready().map_err(js)?;
        session.renderer_mut().grant_ready_chrome().map_err(js)?;
        let now = now_ns();
        session.frame_deferring_publication(now, now).map_err(js)?;
        sleep(4.).await;
    }
    Ok(())
}

async fn capture(session: &Session) -> Result<Vec<u8>, JsValue> {
    let readback = session.engine().backend().request_capture(ViewColor::Srgb).map_err(js)?;
    Ok(readback.received().await.map_err(js)?.bytes)
}

async fn backed_tiles(session: &Session) -> Result<usize, JsValue> {
    let document = session.engine().document();
    let Some(layer_core::SourceTarget::Paint(handle)) = document.working.target else { return Err(js("The drawing has no paint target")) };
    let raster = document.artwork.paint.get(handle).ok_or_else(|| js("The paint target has no layer"))?.raster.clone();
    let data = raster.await_data().await.map_err(js)?;
    for tile in data.tiles.values() {
        tile.await_backing().await.map_err(js)?;
    }
    Ok(data.tiles.len())
}

async fn transform(session: &mut Session) -> Result<(), JsValue> {
    let busy = |session: &Session| session.command(CommandId::CancelTransform).enabled;
    let refused = |session: &Session, what: &str| js(session.state().notice.as_ref().map_or(what, |notice| &notice.text));
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).map_err(js)?;
    settle(session, |session| session.state().layer_tools.tool == LayerCanvasTool::Transform || !busy(session)).await?;
    if session.state().layer_tools.tool != LayerCanvasTool::Transform { return Err(refused(session, "Transform did not open")); }
    let revision = session.engine().document().revision;
    for command in [CommandId::TransformFlipHorizontal, CommandId::ApplyTransform] {
        let _ = session.dispatch(UiAction::Invoke { command }).map_err(js)?;
    }
    settle(session, |session| !busy(session)).await?;
    if session.engine().document().revision == revision { return Err(refused(session, "Transform did not apply")); }
    Ok(())
}

fn pen(session: &mut Session, sequence: u64, phase: PenPhase, x: f32) {
    let [a, b, c, d, x0, y0] = session.camera().document_to_surface();
    let y = EXTENT as f32 / 2.;
    session.pen(PenEvent {
        device_id: 1,
        sequence,
        timestamp_ns: now_ns(),
        view_revision: session.camera().revision,
        phase,
        tool: ToolKind::Pen,
        surface_position: layer_core::Point { x: a * x + c * y + x0, y: b * x + d * y + y0 },
        pressure: if phase == PenPhase::Up { 0. } else { 1. },
        tilt_radians: [0.; 2],
        twist_radians: 0.,
        distance: 0.,
        flags: SampleFlags::PRIMARY,
    });
}

#[wasm_bindgen]
pub async fn draw_stroke(canvas: web_sys::HtmlCanvasElement, glue: String) -> Result<u32, JsValue> {
    console_error_panic_hook::set_once();
    ctk_web::set_glue_url(&glue);
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let platform = platform();
    let instance = layer_host::gpu::process_instance((platform.instance_descriptor)());
    let gpu = layer_host::gpu::process_gpu_headless(&instance, &localizer, wgpu::PowerPreference::HighPerformance).await.map_err(js)?;
    install_raster_workers(&gpu.factory, FrameLoopHost.worker_lane("capy-raster-encode").map_err(js)?, FrameLoopHost.worker_lane("capy-raster-decode").map_err(js)?);
    let document = layer_ui::new_drawing(EXTENT, EXTENT, &localizer).map_err(js)?;
    let mut worker = RenderWorker::new_with_host(&FrameLoopHost, ctk_runtime::platform::CONTENT_STAGE, platform, WebCanvasParent::new(canvas), None, Arc::new(Wake),
        document.composition().color, localizer, None, None).map_err(js)?;
    worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let mut session = layer_ui::UiSession::new(worker, document, [EXTENT; 2], layer_ui::Platform::Web).map_err(js)?;
    session.renderer_mut().finish_startup_catalog().map_err(js)?;
    let (document, brush) = (session.engine().document().clone(), session.engine().brush().clone());
    session.renderer_mut().prepare_startup(document, brush, false).map_err(js)?;
    settle(&mut session, |session| session.engine().backend().startup.brush_ready
        && matches!(session.engine().backend().chrome_status().state(), layer_canvas_host::glass::ChromeState::Visible(..))).await?;
    settle(&mut session, |session| session.engine().backend().frames_idle()).await?;
    let before = capture(&session).await?;
    pen(&mut session, 1, PenPhase::Down, 40.);
    for (step, x) in (48..=216).step_by(8).enumerate() {
        pen(&mut session, step as u64 + 2, PenPhase::Move, x as f32);
        let now = now_ns();
        session.frame_deferring_publication(now, now).map_err(js)?;
        sleep(4.).await;
    }
    pen(&mut session, 100, PenPhase::Up, 216.);
    settle(&mut session, |session| !session.engine().has_active_stroke() && session.engine().backend().frames_idle()).await?;
    let after = capture(&session).await?;
    if backed_tiles(&session).await? == 0 {
        return Err(js("The stroke captured no tiles"));
    }
    transform(&mut session).await?;
    Ok(before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0)
        .filter(|(old, new)| old.iter().zip(new.iter()).any(|(a, b)| a.abs_diff(*b) > 32)).count() as u32)
}
