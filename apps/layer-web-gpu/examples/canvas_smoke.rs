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

async fn open_session(
    canvas: web_sys::HtmlCanvasElement,
    glue: &str,
    document: layer_core::Document,
    extent: [u32; 2],
    localizer: Arc<layer_ui::Localizer>,
) -> Result<Session, JsValue> {
    console_error_panic_hook::set_once();
    ctk_web::set_glue_url(glue);
    let platform = platform();
    let instance = layer_host::gpu::process_instance((platform.instance_descriptor)());
    let gpu = layer_host::gpu::process_gpu_headless(&instance, &localizer, wgpu::PowerPreference::HighPerformance).await.map_err(js)?;
    install_raster_workers(&gpu.factory, ctk_web::transfer_worker_lane("capy-raster-encode").map_err(js)?, FrameLoopHost.worker_lane("capy-raster-decode").map_err(js)?);
    let mut worker = RenderWorker::new_with_host(&FrameLoopHost, ctk_runtime::platform::CONTENT_STAGE, platform, WebCanvasParent::new(canvas), None, Arc::new(Wake),
        document.composition().color, localizer, None, None).map_err(js)?;
    worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
    let mut session = layer_ui::UiSession::new(worker, document, extent, layer_ui::Platform::Web).map_err(js)?;
    session.renderer_mut().finish_startup_catalog().map_err(js)?;
    let (document, brush) = (session.engine().document().clone(), session.engine().brush().clone());
    session.renderer_mut().prepare_startup(document, brush, false).map_err(js)?;
    settle(&mut session, |session| session.engine().backend().startup.brush_ready
        && matches!(session.engine().backend().chrome_status().state(), layer_canvas_host::glass::ChromeState::Visible(..))).await?;
    settle(&mut session, |session| session.engine().backend().frames_idle()).await?;
    Ok(session)
}

fn known_tile_pattern(pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((EXTENT * EXTENT * 4) as usize);
    for y in 0..EXTENT {
        for x in 0..EXTENT {
            bytes.extend_from_slice(&pixel(x, y));
        }
    }
    bytes
}

#[wasm_bindgen]
pub async fn transform_preview_keeps_stroke(canvas: web_sys::HtmlCanvasElement, glue: String) -> Result<(), JsValue> {
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let document = layer_ui::new_drawing(EXTENT, EXTENT, &localizer).map_err(js)?;
    let mut session = open_session(canvas, &glue, document, [EXTENT; 2], localizer).await?;
    let _ = session.dispatch(UiAction::SetZoom { zoom: 0.5 }).map_err(js)?;
    let _ = session.dispatch(UiAction::SetBrushSize { value: 48. }).map_err(js)?;
    settle(&mut session, |s| s.engine().backend().frames_idle()).await?;
    let before = capture(&session).await?;
    pen(&mut session, 1, PenPhase::Down, 48.);
    for (step, x) in (56..=208).step_by(8).enumerate() {
        pen(&mut session, step as u64 + 2, PenPhase::Move, x as f32);
        let now = now_ns();
        session.frame_deferring_publication(now, now).map_err(js)?;
        sleep(4.).await;
    }
    pen(&mut session, 100, PenPhase::Up, 208.);
    settle(&mut session, |s| !s.engine().has_active_stroke() && s.engine().backend().frames_idle()).await?;
    if backed_tiles(&session).await? == 0 { return Err(js("Stroke captured no tiles")); }
    let edited = capture(&session).await?;
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).map_err(js)?;
    settle(&mut session, |s| s.state().layer_tools.tool == LayerCanvasTool::Transform && s.engine().backend().frames_idle()).await?;
    let preview = capture(&session).await?;
    let changed = |image: &[u8]| before.as_chunks::<4>().0.iter().zip(image.as_chunks::<4>().0)
        .filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(a, b)| a.abs_diff(*b) > 32)).count();
    let (edited, preview) = (changed(&edited), changed(&preview));
    if edited < 500 || preview * 2 < edited {
        return Err(js(format!("Transform must preview the completed stroke: {edited} painted pixels, {preview} preview pixels")));
    }
    Ok(())
}

#[wasm_bindgen]
pub async fn draw_stroke(canvas: web_sys::HtmlCanvasElement, glue: String) -> Result<u32, JsValue> {
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let document = layer_ui::new_drawing(EXTENT, EXTENT, &localizer).map_err(js)?;
    let mut session = open_session(canvas, &glue, document, [EXTENT; 2], localizer).await?;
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
    if backed_tiles(&session).await? == 0 {
        return Err(js("The transform captured no tiles"));
    }
    Ok(before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0)
        .filter(|(old, new)| old.iter().zip(new.iter()).any(|(a, b)| a.abs_diff(*b) > 32)).count() as u32)
}

#[wasm_bindgen]
pub async fn capture_chunk_with_comparison_tail(canvas: web_sys::HtmlCanvasElement, glue: String) -> Result<u32, JsValue> {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let extent = [EXTENT * 2, EXTENT];
    let mut document = layer_ui::new_drawing(extent[0], extent[1], &localizer).map_err(js)?;
    let descriptor = RasterPlane::Color.descriptor(document.composition().color);
    let [sx0, sy0, sx1, sy1] = [128u32, 64u32, 384u32, 192u32];
    let left_before = known_tile_pattern(|x, y| [x as u8, y as u8, (x ^ y) as u8, 255]);
    let right_before = known_tile_pattern(|x, y| [(255 - x) as u8, (255 - y) as u8, ((x + y) & 0xff) as u8, 255]);
    let left_expected = known_tile_pattern(|x, y| {
        if x >= sx0 && y >= sy0 && y < sy1 { [0, 0, 0, 0] } else { [x as u8, y as u8, (x ^ y) as u8, 255] }
    });
    let right_expected = known_tile_pattern(|x, y| {
        if x < sx1 - EXTENT && y >= sy0 && y < sy1 { [0, 0, 0, 0] } else { [(255 - x) as u8, (255 - y) as u8, ((x + y) & 0xff) as u8, 255] }
    });
    let left_key = TileKey { plane: RasterPlane::Color, coordinate: [0, 0] };
    let right_key = TileKey { plane: RasterPlane::Color, coordinate: [1, 0] };
    let Some(layer_core::SourceTarget::Paint(handle)) = document.working.target else {
        return Err(js("The drawing has no paint target"));
    };
    document.artwork.paint.get_mut(handle).ok_or_else(|| js("The paint target has no layer"))?.raster = RasterRevision::backed(RasterData {
        tiles: [
            (left_key, RasterTile::backed(TileBlob::encode(descriptor, &left_before).map_err(js)?)),
            (right_key, RasterTile::backed(TileBlob::encode(descriptor, &right_before).map_err(js)?)),
        ].into(),
        watercolor: None,
    });
    let row_words = extent[0].div_ceil(4) as usize;
    let mut mask_words = vec![0u32; row_words * extent[1] as usize];
    for y in sy0..sy1 {
        for x in (sx0..sx1).step_by(4) {
            mask_words[y as usize * row_words + x as usize / 4] = 0xffff_ffff;
        }
    }
    document.working.selection = Some(layer_core::Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent, [sx0, sy0, sx1, sy1], mask_words).map_err(js)?,
    )));
    let mut session = open_session(canvas, &glue, document, extent, localizer).await?;
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::ClearSelected }).map_err(js)?;
    settle(&mut session, |session| !session.engine().raster_backing_pending() && session.engine().backend().frames_idle()).await?;
    let raster = session.engine().document().artwork.paint.get(handle)
        .ok_or_else(|| js("The paint target has no layer"))?.raster.clone();
    let data = raster.await_data().await.map_err(js)?;
    if data.tiles.len() != 2 {
        return Err(js(format!("Expected 2 captured tiles, got {}", data.tiles.len())));
    }
    for (key, expected_pixels) in [(left_key, &left_expected), (right_key, &right_expected)] {
        let tile = data.tiles.get(&key).ok_or_else(|| js(format!("Missing tile {key:?}")))?;
        let actual_blob = tile.await_backing().await.map_err(js)?;
        let expected_blob = TileBlob::encode(descriptor, expected_pixels).map_err(js)?;
        if actual_blob.descriptor != expected_blob.descriptor {
            return Err(js(format!("Tile {key:?} descriptor mismatch")));
        }
        let decoded = actual_blob.decode_async_on_worker().await.map_err(js)?;
        if decoded != *expected_pixels {
            let mismatch = decoded.iter().zip(expected_pixels.iter()).position(|(a, b)| a != b).unwrap_or(0);
            return Err(js(format!(
                "Tile {key:?} decoded pixels differed at byte {mismatch}: got {:?} expected {:?}",
                &decoded[mismatch..(mismatch + 4).min(decoded.len())],
                &expected_pixels[mismatch..(mismatch + 4).min(expected_pixels.len())]
            )));
        }
        if actual_blob.encoded_fingerprint() != expected_blob.encoded_fingerprint() {
            return Err(js(format!("Tile {key:?} encoded fingerprint differed from old encoder")));
        }
        if actual_blob.memory_compressed().map_err(js)? != expected_blob.memory_compressed().map_err(js)? {
            return Err(js(format!("Tile {key:?} compressed bytes differed from old encoder")));
        }
        let version = tile.content_version();
        let resolved = version.resolved().ok_or_else(|| js(format!("Comparison tail left tile {key:?} unresolved")))?;
        if resolved != version.authored() || resolved == version.identity() {
            return Err(js(format!(
                "Comparison tail for {key:?}: resolved_eq_authored={} resolved_eq_identity={}",
                resolved == version.authored(),
                resolved == version.identity()
            )));
        }
    }
    let _ = session.dispatch(UiAction::SetColor { rgba: [0.3, 0.6, 0.9, 1.] }).map_err(js)?;
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::FillSelection }).map_err(js)?;
    settle(&mut session, |session| !session.engine().raster_backing_pending() && session.engine().backend().frames_idle()).await?;
    let changed_raster = session.engine().document().artwork.paint.get(handle)
        .ok_or_else(|| js("The paint target has no layer"))?.raster.clone();
    let changed_data = changed_raster.await_data().await.map_err(js)?;
    for key in [left_key, right_key] {
        let tile = changed_data.tiles.get(&key).ok_or_else(|| js(format!("Missing changed tile {key:?}")))?;
        let _ = tile.await_backing().await.map_err(js)?;
        let version = tile.content_version();
        let resolved = version.resolved().ok_or_else(|| js(format!("Comparison tail left changed tile {key:?} unresolved")))?;
        if resolved != version.identity() || resolved == version.authored() {
            return Err(js(format!("Comparison tail did not resolve non-canonical pixels as changed for tile {key:?}")));
        }
    }
    Ok(data.tiles.len() as u32)
}
