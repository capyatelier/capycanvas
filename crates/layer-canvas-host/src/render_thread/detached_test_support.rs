use layer_core::{authored::SourceTarget, raster::{RasterData, RasterPlane, RasterTile, TILE_SIZE, TileBlob, TileKey}};
use super::{BackendError, CanvasRenderer, DetachedWorker, Frame, FramePacket, LiveCandidatePresentation, MEMORY_REFUSED, Ordering, submit_frame};

struct MemoryRefusal;

impl CanvasRenderer for MemoryRefusal {
    type Error = BackendError;
    fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
    fn end_wash(&mut self, _: layer_core::authored::SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    fn is_memory_refusal(error: &BackendError) -> bool { *error == MEMORY_REFUSED }
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), BackendError> { Ok(()) }
    fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), BackendError> { Ok(()) }
    fn release_asset(&mut self, _: &layer_core::AssetId) {}
    fn submit(&mut self, _: FramePacket<'_>) -> Result<(), BackendError> { Ok(()) }
    fn submission_turn(&mut self, packet: FramePacket<'_>, _: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<BackendError> {
        layer_render::SubmissionTurn::Refused(layer_render::DrawnInk::default().refusal(packet.operation()), MEMORY_REFUSED)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LoggedPacket {
    pub live: Option<layer_render::LiveEditFrame>,
    pub restores: usize,
    pub commit: bool,
    pub preview: Option<(bool, f32)>,
}

impl LoggedPacket {
    fn of(frame: &Frame) -> Self {
        let preview = frame.batches.iter().find(|batch| batch.kind == layer_render::DabBatchKind::Preview && batch.dab_count > 0);
        Self {
            live: frame.live_edit_frame,
            restores: frame.restore_rasters.len(),
            commit: frame.commit_rasters,
            preview: preview.map(|batch| (batch.style.is_stamp(), batch.style.diameter)),
        }
    }
}

fn back(frame: &Frame) {
    if let Some((target, stroke)) = &frame.stamp_publication {
        let _ = stroke.publish(Ok(painted(*target, frame.scene.view().composition().color)));
    }
    for (root, _) in &frame.pending_rasters.0 { let _ = root.publish(Ok(Default::default())); }
}

fn painted(target: SourceTarget, color: layer_core::color::DocumentColor) -> RasterData {
    let plane = if target.is_coverage() { RasterPlane::Mask } else { RasterPlane::Color };
    let descriptor = plane.descriptor(color);
    let fill = if descriptor.sample == layer_core::color::SampleType::Float { 0 } else { 0xff };
    let pixels = vec![fill; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &pixels).unwrap());
    RasterData { tiles: [(TileKey { plane, coordinate: [0; 2] }, tile)].into_iter().collect(), watercolor: None }
}

impl DetachedWorker {
    pub fn publish_backing(&mut self) { self.publishes_backing = true; }
    pub fn hold_backing(&mut self, held: bool) {
        if held {
            self.held_backing.get_or_insert_with(Vec::new);
        } else {
            for frame in self.held_backing.take().unwrap_or_default() { back(&frame); }
            self.wake.wake_canvas();
        }
    }
    pub fn record_live_frames(&mut self) { self.live_frames.get_or_insert_with(Vec::new); }
    pub fn hold_frames(&mut self, held: bool) {
        if held {
            self.held_frames.get_or_insert_with(Vec::new);
        } else {
            for frame in self.held_frames.take().unwrap_or_default() { self.finish_frame(frame); }
        }
    }
    pub fn held(&self) -> Vec<LoggedPacket> {
        self.held_frames.iter().flatten().map(LoggedPacket::of).collect()
    }
    pub fn release_held(&mut self, count: usize) {
        let held = self.held_frames.as_mut().map(|held| held.drain(..count.min(held.len())).collect::<Vec<_>>()).unwrap_or_default();
        for frame in held { self.finish_frame(frame); }
    }
    pub fn refuse_held_for_memory(&mut self) -> usize {
        let mut held = self.held_frames.take().unwrap_or_default();
        let mut candidates = LiveCandidatePresentation::default();
        let mut refused = held.remove(0);
        let refusal = submit_frame(&mut MemoryRefusal, &mut refused, &self.report, &mut candidates);
        assert!(matches!(refusal, std::task::Poll::Ready(Ok(Some(_)))), "the held frame is refused for memory");
        let queued = held.len();
        held.retain_mut(|frame| !frame.withdraw_refused(&self.report, candidates.failed));
        let withdrawn = queued - held.len();
        self.held_frames = Some(held);
        self.in_flight.fetch_sub(1 + withdrawn, Ordering::AcqRel);
        self.wake.wake_canvas();
        self.wake.canvas_frames_submitted(1 + withdrawn);
        withdrawn
    }
    pub fn take_packets(&mut self) -> Vec<LoggedPacket> {
        self.live_frames.as_mut().map(std::mem::take).unwrap_or_default()
    }
    pub fn take_held_replies(&mut self) -> Vec<layer_render::LiveEditOutcome> {
        self.held_live_outcomes.drain(..).collect()
    }
    pub fn send_live_outcome(&mut self, outcome: layer_render::LiveEditOutcome) {
        self.report.live_edit_outcomes.lock().unwrap().push_back(outcome);
        self.report.has_live_edit_outcomes.store(true, Ordering::Release);
    }
    pub(super) fn finish_frame(&mut self, frame: Frame) {
        let doc = (frame.scene.view().owner(), frame.scene.view().artwork().id);
        *self.last_document.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(doc);
        if self.publishes_backing && self.held_backing.is_none() { back(&frame); }
        if let Some(log) = &mut self.live_frames {
            log.push(LoggedPacket::of(&frame));
        }
        self.reply_to_live_frame(&frame);
        self.sync_presented_receipt();
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        self.wake.canvas_frames_submitted(1);
        self.frames += 1;
        if let Some(held) = &mut self.held_backing { held.push(frame); }
    }
    pub fn take_live_frames(&mut self) -> Vec<(Option<(u64, u64)>, usize)> {
        self.take_packets().into_iter().map(|packet| (packet.live.map(|live| (live.attempt.0, live.candidate)), packet.restores)).collect()
    }
    pub fn reply_live(&mut self, keep: usize) {
        while self.held_live_outcomes.len() > keep {
            let outcome = self.held_live_outcomes.pop_front().unwrap();
            self.send_live_outcome(outcome);
        }
    }
    fn reply_to_live_frame(&mut self, frame: &Frame) {
        let Some(live) = frame.live_edit_frame.filter(|_| frame.commit_rasters) else { return };
        let drawn = frame.batches.iter().any(|batch| batch.kind == layer_render::DabBatchKind::Preview && batch.dab_count > 0);
        let kind = match live.mode {
            layer_render::LiveEditFrameMode::Preview if drawn => layer_render::LiveEditOutcomeKind::Rendered,
            layer_render::LiveEditFrameMode::IntentionalEmpty => layer_render::LiveEditOutcomeKind::IntentionalEmpty,
            _ => return,
        };
        self.held_live_outcomes.push_back(live.outcome(kind));
        if self.live_frames.is_none() {
            self.reply_live(0);
        }
    }
}
