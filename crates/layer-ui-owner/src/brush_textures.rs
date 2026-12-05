use crate::capy_app::{
    BRUSH_STAMP_NAMESPACE, BRUSH_SWATCH_NAMESPACE, brush_stamp_key, brush_stamp_pool,
    brush_swatch_key, brush_swatch_pool,
};
use crate::owner::OwnerSender;
use crate::owner_state::{BrushPixelsReady, OwnerMsg};
use crate::pixel_work::PixelWorker;
use ctk_runtime::state::{CompMsg, TextureKey, TexturePoolSpec};
use layer_render::CanvasRenderer;
use layer_ui::{BrushStamp, UiSession};
use std::collections::HashMap;

pub(crate) struct BrushTextureUploads {
    worker: PixelWorker,
    owner: OwnerSender,
    next_ticket: u64,
    swatches: HashMap<u32, u64>,
    preview_token: Option<u64>,
    preview_inflight: Option<u64>,
    preview_expected: Option<u64>,
    preview_waiting: Option<(u64, BrushStamp)>,
}

impl BrushTextureUploads {
    pub fn new(worker: PixelWorker, owner: OwnerSender) -> Self {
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

    fn submit(&mut self, key: TextureKey, pool: TexturePoolSpec, stamp: BrushStamp) -> Option<u64> {
        self.next_ticket = self.next_ticket.wrapping_add(1).max(1);
        let ticket = self.next_ticket;
        let owner = self.owner.clone();
        self.worker.submit(move || {
            let mut rgba = Vec::with_capacity(stamp.alpha.len() * 4);
            for a in stamp.alpha { rgba.extend_from_slice(&[a, a, a, a]); }
            owner.send(OwnerMsg::BrushPixelsReady(BrushPixelsReady {
                ticket, key, pool, width: stamp.width, height: stamp.height, rgba,
            }));
        }).then_some(ticket)
    }

    pub fn queue_swatch(&mut self, id: u32, stamp: BrushStamp) {
        let key = brush_swatch_key(id, stamp.width, stamp.height, stamp.request_id);
        if let Some(ticket) = self.submit(key, brush_swatch_pool(), stamp) {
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
            let ticket = self.submit(key, brush_stamp_pool(), stamp);
            self.preview_inflight = ticket;
            self.preview_expected = ticket;
        }
    }

    pub fn accept(&mut self, ready: BrushPixelsReady) -> Option<CompMsg> {
        let accepted = match ready.key.namespace {
            BRUSH_SWATCH_NAMESPACE => {
                let id = ready.key.id as u32;
                if self.swatches.get(&id) != Some(&ready.ticket) { return None; }
                self.swatches.remove(&id);
                true
            }
            BRUSH_STAMP_NAMESPACE => {
                if self.preview_inflight != Some(ready.ticket) { return None; }
                self.preview_inflight = None;
                let accepted = self.preview_expected.take() == Some(ready.ticket)
                    && self.preview_token == Some(ready.key.id);
                accepted
            }
            _ => false,
        };
        accepted.then_some(CompMsg::UploadTexture {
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
    fn preview_worker_keeps_only_latest_geometry_and_discards_cancelled_receipts() {
        let worker = PixelWorker::new().unwrap();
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
