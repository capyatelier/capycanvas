#![cfg(target_arch = "wasm32")]
use ctk_web::{FrameLoopHost, now_ns};
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::render_thread::{RenderWorker, WakeHost};
use layer_canvas_host::surface::{Geometry, OutputScale};
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_web_gpu::canvas::{WebCanvasParent, platform};
use std::rc::Rc;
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

fn encode_tiles(bytes: &[u8], descriptors: Vec<layer_core::color::PixelDescriptor>) -> Result<Vec<layer_core::raster::TileBlob>, String> {
    let mut offset = 0;
    descriptors.into_iter().map(|descriptor| {
        let size = descriptor.byte_len([layer_core::raster::TILE_SIZE; 2]).ok_or("Unsupported raster pixels")?;
        let raw = bytes.get(offset..offset + size).ok_or("Incomplete raster chunk")?;
        offset += size;
        layer_core::raster::TileBlob::encode(descriptor, raw)
    }).collect()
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
        session.frame(now, now).map_err(js)?;
        sleep(4.).await;
    }
    Ok(())
}

async fn capture(session: &Session) -> Result<Vec<u8>, JsValue> {
    let readback = session.engine().backend().request_capture(ViewColor::Srgb).map_err(js)?;
    Ok(readback.received().await.map_err(js)?.bytes)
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
pub async fn draw_stroke(canvas: web_sys::HtmlCanvasElement) -> Result<u32, JsValue> {
    console_error_panic_hook::set_once();
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let platform = platform();
    let instance = layer_host::gpu::process_instance((platform.instance_descriptor)());
    let gpu = layer_host::gpu::process_gpu_headless(&instance, &localizer, wgpu::PowerPreference::HighPerformance).await.map_err(js)?;
    gpu.factory.set_renderer_setup(Rc::new(|renderer| renderer.set_browser_raster_encoder(
        Rc::new(|bytes, descriptors| Box::pin(async move { encode_tiles(&bytes, descriptors) })))));
    let document = layer_ui::new_drawing(EXTENT, EXTENT, &localizer).map_err(js)?;
    let mut worker = RenderWorker::new_with_host(&FrameLoopHost, ctk_runtime::platform::CONTENT_STAGE, platform, WebCanvasParent::new(canvas), None, Arc::new(Wake),
        document.composition().color, localizer, None).map_err(js)?;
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
        session.frame(now, now).map_err(js)?;
        sleep(4.).await;
    }
    pen(&mut session, 100, PenPhase::Up, 216.);
    settle(&mut session, |session| !session.engine().has_active_stroke() && session.engine().backend().frames_idle()).await?;
    let after = capture(&session).await?;
    Ok(before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0)
        .filter(|(old, new)| old.iter().zip(new.iter()).any(|(a, b)| a.abs_diff(*b) > 32)).count() as u32)
}
