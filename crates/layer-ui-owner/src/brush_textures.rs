use crate::capy_app::{brush_stamp_key, brush_stamp_pool, brush_swatch_key, brush_swatch_pool};
use layer_ui_app::TextureNamespace;
use crate::owner::OwnerSender;
use crate::owner_state::{BrushPixelsReady, OwnerMsg};
use crate::{pixel_work::premultiply_rgba8, worker::SerialWorker};
use ctk_runtime::state::{CompMsg, TextureKey, TexturePoolSpec};
use layer_render::CanvasRenderer;
use layer_ui::{BrushStamp, SWATCH_FRAME, Theme, UiSession};
use layer_ui_kit::components::controls::BrushSwatchTexture;
use std::collections::HashMap;

const BUNDLED_SWATCH_REVISION: u64 = 1;

fn bundled_rgba(id: u32) -> Option<Vec<u8>> {
    let [width, height] = BrushSwatchTexture::BUNDLED_SIZE;
    let stride = width as usize * 4;
    let mut atlas = Vec::with_capacity(stride * height as usize);
    for theme in [Theme::Light, Theme::Dark] {
        let bytes = layer_ui::bundled_brush_preview(id, theme)?;
        let (extent, mut rgba) = layer_color::photo::decode_rgba8_webp(bytes).ok()?;
        if extent != SWATCH_FRAME { return None; }
        premultiply_rgba8(&mut rgba);
        if theme == Theme::Dark {
            atlas.extend_from_slice(&rgba[..stride]);
        }
        atlas.extend_from_slice(&rgba);
        if theme == Theme::Light {
            atlas.extend_from_slice(&rgba[rgba.len() - stride..]);
        }
    }
    Some(atlas)
}

pub(crate) struct BrushTextureUploads {
    worker: SerialWorker,
    owner: OwnerSender,
    next_ticket: u64,
    swatches: HashMap<u32, u64>,
    preview_token: Option<u64>,
    preview_inflight: Option<u64>,
    preview_expected: Option<u64>,
    preview_waiting: Option<(u64, BrushStamp)>,
}

impl BrushTextureUploads {
    pub fn new(worker: SerialWorker, owner: OwnerSender) -> Self {
        Self {
            worker, owner, next_ticket: 0, swatches: HashMap::new(),
            preview_token: None, preview_inflight: None, preview_expected: None, preview_waiting: None,
        }
    }

    pub fn reset_renderer(&mut self) {
        self.swatches.clear();
        self.set_preview_token(self.preview_token);
    }

    pub fn set_preview_token(&mut self, token: Option<u64>) {
        self.preview_token = token;
        self.preview_expected = None;
        self.preview_waiting = None;
    }

    pub fn swatch_pending(&self, id: u32) -> bool { self.swatches.contains_key(&id) }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn pending(&self) -> bool {
        !self.swatches.is_empty() || self.preview_inflight.is_some() || self.preview_waiting.is_some()
    }

    fn submit(&mut self, key: TextureKey, pool: TexturePoolSpec, [width, height]: [u32; 2],
        pixels: impl FnOnce() -> Vec<u8> + Send + 'static) -> Option<u64> {
        self.next_ticket = self.next_ticket.wrapping_add(1).max(1);
        let ticket = self.next_ticket;
        let owner = self.owner.clone();
        self.worker.submit(move || {
            owner.send(OwnerMsg::BrushPixelsReady(BrushPixelsReady { ticket, key, pool, width, height, rgba: pixels() }));
        }).then_some(ticket)
    }

    fn submit_mask(&mut self, key: TextureKey, pool: TexturePoolSpec, stamp: BrushStamp) -> Option<u64> {
        self.submit(key, pool, [stamp.width, stamp.height], move || stamp.alpha.into_iter().flat_map(|a| [a; 4]).collect())
    }

    pub fn queue_bundled_swatch(&mut self, id: u32, known: Option<u64>) {
        if known == Some(BUNDLED_SWATCH_REVISION) || self.swatch_pending(id) { return; }
        let [w, h] = BrushSwatchTexture::BUNDLED_SIZE;
        let key = brush_swatch_key(id, w, h, BUNDLED_SWATCH_REVISION);
        if let Some(ticket) = self.submit(key, brush_swatch_pool(), [w, h], move || bundled_rgba(id).unwrap_or_default()) {
            self.swatches.insert(id, ticket);
        }
    }

    pub fn queue_swatch(&mut self, id: u32, stamp: BrushStamp) {
        let key = brush_swatch_key(id, stamp.width, stamp.height, stamp.request_id);
        if let Some(ticket) = self.submit_mask(key, brush_swatch_pool(), stamp) {
            self.swatches.insert(id, ticket);
        }
    }

    pub fn queue_preview(&mut self, token: u64, stamp: BrushStamp) {
        if self.preview_token != Some(token) { return; }
        self.preview_expected = None;
        self.preview_waiting = Some((token, stamp));
        self.resume_preview();
    }

    pub fn resume_preview(&mut self) {
        if self.preview_inflight.is_some() { return; }
        if let Some((token, stamp)) = self.preview_waiting.take() {
            let key = brush_stamp_key(token, &stamp);
            let ticket = self.submit_mask(key, brush_stamp_pool(), stamp);
            self.preview_inflight = ticket;
            self.preview_expected = ticket;
        }
    }

    pub fn accept(&mut self, ready: BrushPixelsReady) -> Option<CompMsg> {
        let accepted = match TextureNamespace::of(ready.key.namespace) {
            Some(TextureNamespace::BrushSwatch) => {
                let id = ready.key.id as u32;
                if self.swatches.get(&id) != Some(&ready.ticket) { return None; }
                self.swatches.remove(&id);
                true
            }
            Some(TextureNamespace::BrushStamp) => {
                if self.preview_inflight != Some(ready.ticket) { return None; }
                self.preview_inflight = None;
                self.preview_expected.take() == Some(ready.ticket)
                    && self.preview_token == Some(ready.key.id)
            }
            _ => false,
        };
        (accepted && !ready.rgba.is_empty()).then_some(CompMsg::UploadTexture {
            key: ready.key, pool: ready.pool, width: ready.width, height: ready.height, rgba: ready.rgba,
        })
    }
}

#[derive(Default)]
pub(crate) struct BrushPreviewUpload {
    token: Option<u64>,
    pub(crate) known: Option<u64>,
    pub(crate) pending: bool,
}
impl BrushPreviewUpload {
    pub fn set_token(&mut self, token: Option<u64>) {
        self.token = token;
        self.known = None;
        self.pending = token.is_some();
    }

    pub fn invalidate(&mut self) {
        self.known = None;
        self.pending = self.token.is_some();
    }

    pub fn enabled(&self) -> bool { self.token.is_some() }

    pub fn poll<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, uploads: &mut BrushTextureUploads) {
        if session.engine().has_active_stroke() { return; }
        let Some(token) = self.token else { return };
        if !self.pending {
            uploads.resume_preview();
            return;
        }
        match session.toolbar_stamp(session.state().toolbar_context(), self.known) {
            Ok(Some(stamp)) => {
                self.pending = stamp.pending;
                if !stamp.alpha.is_empty() && stamp.width > 0 && stamp.height > 0 {
                    self.known = Some(stamp.request_id);
                    uploads.queue_preview(token, stamp);
                }
            }
            Ok(None) => {}
            Err(_) => self.pending = false,
        }
        uploads.resume_preview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::platform::LoopWaker;
    use std::sync::Arc;
    use std::time::Duration;

    struct NoopWaker;
    impl LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }

    fn stamp(alpha: u8, extent: f32, width: u32, height: u32) -> BrushStamp {
        BrushStamp { request_id: 1, pending: false, width, height, extent, view_scale: 1., alpha: vec![alpha; (width * height) as usize] }
    }

    #[test]
    fn bundled_brush_uploads_match_every_shipped_theme_image_pixel_for_pixel() {
        let (owner, rx) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let mut uploads = BrushTextureUploads::new(SerialWorker::new("capy-pixels").unwrap(), owner);
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/layer-web/brush-previews");
        for id in layer_ui::brush_ids() {
            uploads.queue_bundled_swatch(id, None);
            let OwnerMsg::BrushPixelsReady(receipt) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!("pixel receipt") };
            let Some(CompMsg::UploadTexture { key, pool, width, height, rgba }) = uploads.accept(receipt) else { panic!("preset {id}") };
            assert_eq!(key.id, u64::from(id));
            assert_eq!(pool, brush_swatch_pool());
            assert_eq!([width, height], BrushSwatchTexture::BUNDLED_SIZE);
            let stride = width as usize * 4;
            assert_eq!(rgba.len(), height as usize * stride);
            for (name, first_row) in [("light", 0), ("dark", height - SWATCH_FRAME[1])] {
                let webp = std::fs::read(directory.join(format!("{id}-{name}.webp"))).unwrap();
                let (size, expected) = layer_color::photo::decode_rgba8_webp(&webp).unwrap();
                assert_eq!(size, SWATCH_FRAME, "preset {id}/{name}");
                let start = first_row as usize * stride;
                let pixels = &rgba[start..start + expected.len()];
                let (pixels, remainder) = pixels.as_chunks::<4>();
                assert!(remainder.is_empty());
                for (i, (actual, pixel)) in pixels.iter().zip(expected.as_chunks::<4>().0).enumerate() {
                    let alpha = f32::from(pixel[3]) / 255.;
                    let premul = |value| (f32::from(value) * alpha).round() as u8;
                    assert_eq!(*actual, [premul(pixel[0]), premul(pixel[1]), premul(pixel[2]), pixel[3]], "preset {id}/{name} pixel {i}");
                }
            }
            let seam = height as usize / 2 * stride;
            assert_eq!(&rgba[seam - stride..seam], &rgba[seam - 2 * stride..seam - stride]);
            assert_eq!(&rgba[seam..seam + stride], &rgba[seam + stride..seam + 2 * stride]);
        }
    }

    #[test]
    fn preview_worker_keeps_only_latest_geometry_and_discards_cancelled_receipts() {
        let worker = SerialWorker::new("capy-pixels").unwrap();
        let (owner, rx) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let mut uploads = BrushTextureUploads::new(worker, owner);
        uploads.set_preview_token(Some(1));
        uploads.queue_preview(1, stamp(20, 1., 1, 1));
        uploads.queue_preview(1, stamp(40, 2., 2, 1));
        uploads.queue_preview(1, stamp(80, 3., 3, 1));
        let OwnerMsg::BrushPixelsReady(stale) = rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("pixel receipt") };
        assert!(uploads.accept(stale).is_none());
        assert!(rx.try_recv().is_err());
        uploads.resume_preview();
        let OwnerMsg::BrushPixelsReady(latest) = rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("pixel receipt") };
        let Some(CompMsg::UploadTexture { width, height, key, rgba, .. }) = uploads.accept(latest) else { panic!("latest preview") };
        assert_eq!((width, height), (3, 1));
        assert_eq!(f32::from_bits((key.sub_id >> 32) as u32), 3.);
        assert_eq!(rgba, vec![80; 12]);

        uploads.queue_preview(1, stamp(90, 4., 1, 1));
        uploads.set_preview_token(Some(2));
        let OwnerMsg::BrushPixelsReady(cancelled) = rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("pixel receipt") };
        assert!(uploads.accept(cancelled).is_none());
    }
}
