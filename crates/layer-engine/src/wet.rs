use super::*;
use layer_core::{authored::ArtworkCapture, raster::RasterRevision};
use std::collections::{BTreeMap, BTreeSet};

const DISPLAY_RATES: [u32; 5] = [30, 45, 60, 90, 120];
const DISPLAY_INTERVALS: usize = 16;
const BUSY: &str = "Raster backing is busy; retry the edit";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WetCapture(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WetCaptureError {
    RendererStopped,
    Failed(String),
}
impl fmt::Display for WetCaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RendererStopped => formatter.write_str("Renderer stopped before raster submission"),
            Self::Failed(detail) => formatter.write_str(detail),
        }
    }
}

use layer_render::WetContext as WashContext;

#[derive(Clone)]
enum Ending {
    Keep,
    All,
    Only(BTreeSet<SourceTarget>),
}
impl Ending {
    fn ends(&self, target: SourceTarget) -> bool {
        match self {
            Self::Keep => false,
            Self::All => true,
            Self::Only(targets) => targets.contains(&target),
        }
    }
}

struct Boundary {
    document: Document,
    checkpoint: u64,
    context: layer_core::EvaluationContext,
    targets: BTreeSet<SourceTarget>,
}

struct Waiter {
    capture: WetCapture,
    input: usize,
    scope: Option<BTreeSet<SourceTarget>>,
    snapshot: Option<u64>,
    ending: Ending,
    boundary: Option<Boundary>,
}

#[derive(Default)]
struct Display { presented: Option<u64>, intervals: std::collections::VecDeque<u64>, estimated: Option<u32>, reported: Option<u32>, hertz: Option<u32> }

#[derive(Default)]
pub(super) struct WetTargets {
    sent: BTreeMap<SourceTarget, Vec<StrokeId>>,
    contexts: BTreeMap<SourceTarget, WashContext>,
    reported: BTreeMap<SourceTarget, Option<layer_core::raster::RasterIdentity>>,
    ended: BTreeSet<SourceTarget>,
    handoffs: BTreeSet<SourceTarget>,
    navigation: Vec<(SourceTarget, RasterRevision)>,
    pen_down: Option<PenDown>,
    latest_up: Option<(SourceTarget, layer_core::raster::RasterIdentity)>,
    rewind_capable: bool,
    painted: BTreeSet<SourceTarget>,
    restoring: BTreeMap<SourceTarget, layer_core::raster::RasterIdentity>,
    freezes: BTreeMap<SourceTarget, u64>,
    refusals: Vec<SourceTarget>,
    refresh: Option<WetRefresh>,
    waiting: Vec<Waiter>,
    completed: BTreeMap<WetCapture, Result<Option<ArtworkCapture>, WetCaptureError>>,
    issued: u64,
    generation: u64,
    changed_at: Option<web_time::Instant>,
    held: bool,
    display: Display,
    pub(super) evaporation: Option<f32>,
}

struct PenDown {
    contact: (u64, u64),
    target: SourceTarget,
    revision: layer_core::raster::RasterIdentity,
    submitted: bool,
}

struct WetRefresh {
    roots: Vec<(SourceTarget, RasterRevision, bool)>,
    waiters: Vec<Waiter>,
    error: Option<String>,
    submitted: bool,
}

impl WetTargets {
    pub(super) fn expect_restore(&mut self, target: SourceTarget, revision: layer_core::raster::RasterIdentity) {
        if self.rewind_capable && self.painted.contains(&target) { self.restoring.insert(target, revision); }
    }
    pub(super) fn awaits_restore(&self, target: SourceTarget, revision: layer_core::raster::RasterIdentity) -> bool {
        self.restoring.get(&target) == Some(&revision)
    }
    pub(super) fn retain_restores(&mut self, document: &Document) {
        self.restoring.retain(|target, revision| document.target_raster(*target).is_some_and(|raster| raster.identity() == *revision));
    }
    pub(super) fn fail_displaced_refresh(&mut self, document: &Document) {
        let Some(refresh) = self.refresh.as_ref().filter(|refresh| !refresh.submitted) else { return };
        for (target, root, _) in &refresh.roots {
            if document.target_raster(*target).is_none_or(|current| current.identity() != root.identity()) {
                let _ = root.publish(Err(DocumentError::WetLayer(*target).to_string()));
            }
        }
    }
    pub(super) fn acknowledge(&mut self, restore: layer_render::WetRestore) {
        let layer_render::WetRestore { target, revision, wash } = restore;
        if !self.awaits_restore(target, revision) { return; }
        self.restoring.remove(&target);
        self.freezes.remove(&target);
        if wash.is_err() {
            let refused = self.waiting.extract_if(.., |waiter| waiter.boundary.as_ref().is_some_and(|b| b.targets.contains(&target)));
            self.completed.extend(refused.map(|waiter| (waiter.capture, Err(WetCaptureError::Failed("Could not restore the wet paint".into())))));
        }
        if let Ok(Some((stroke, context))) = wash {
            self.ended.remove(&target);
            self.sent.insert(target, vec![stroke]);
            self.contexts.insert(target, context);
        } else {
            self.ended.insert(target);
            self.sent.remove(&target);
            self.contexts.remove(&target);
        }
    }
    pub(super) fn capture_receipt(&mut self, packet: layer_render::FramePacket<'_>, publication: Option<&RasterRevision>) {
        self.latest_up = publication.filter(|_| packet.commit_rasters).and_then(|publication| {
            packet.dab_batches.iter().rev().find(|batch| batch.stroke_end && batch.style.execution == BrushExecution::Watercolor
                && packet.scene.raster(batch.target) == Some(publication)).map(|batch| (batch.target, publication.identity()))
        });
    }
    pub(super) fn unsubmitted(&self) -> bool {
        self.refresh.as_ref().is_some_and(|refresh| !refresh.submitted) || self.pen_down.as_ref().is_some_and(|down| !down.submitted)
    }
    pub(super) fn flowing(&self) -> bool {
        self.targets().iter().any(|target| !self.freezes.contains_key(target))
    }
    pub(super) fn demand(&self) -> Option<layer_render::FrameDemand> {
        (self.refresh.is_some() || !self.waiting.is_empty() || !self.handoffs.is_empty()).then_some(layer_render::FrameDemand::Work)
    }
    fn history_waits_for_root(&self, root: &RasterRevision) -> bool {
        if self.rewind_capable { root.try_data().is_none() } else { !root.host_backed() }
    }
    pub(super) fn history_waits_for_refresh(&self) -> bool {
        self.refresh.as_ref().is_some_and(|refresh| !refresh.submitted || !refresh.waiters.is_empty()
            || refresh.roots.iter().any(|(_, root, ending)| !ending || self.history_waits_for_root(root)))
    }
    pub(super) fn submitted(&mut self, batches: &[DabBatch], commit: bool, active: Option<StrokeId>) -> bool {
        if commit && let Some(down) = &mut self.pen_down { down.submitted = true; }
        if commit && let Some(refresh) = self.refresh.as_mut().filter(|refresh| !refresh.submitted) {
            refresh.submitted = true;
            let handed = refresh.waiters.extract_if(.., |waiter| refresh.error.is_none() && waiter.snapshot.is_none() && matches!(waiter.ending, Ending::Only(_)));
            self.completed.extend(handed.map(|waiter| (waiter.capture, Ok(None))));
            for (target, _, end) in &refresh.roots {
                if !*end { continue; }
                self.sent.remove(target);
                self.contexts.remove(target);
                self.freezes.remove(target);
                self.handoffs.remove(target);
                self.ended.insert(*target);
            }
        }
        let mut wet_active = false;
        for batch in batches.iter().filter(|batch| wet_batch(batch)) {
            self.painted.insert(batch.target);
            let strokes = self.sent.entry(batch.target).or_default();
            if strokes.last() != Some(&batch.stroke_id) { strokes.push(batch.stroke_id); }
            self.contexts.insert(batch.target, WashContext::of(&batch.style));
            self.ended.remove(&batch.target);
            self.freezes.remove(&batch.target);
            self.generation += 1;
            self.changed_at = Some(web_time::Instant::now());
            wet_active |= active == Some(batch.stroke_id);
        }
        wet_active
    }
    pub(super) fn refused(&mut self, stroke: StrokeId) {
        for strokes in self.sent.values_mut() { strokes.retain(|sent| *sent != stroke); }
        self.sent.retain(|_, strokes| !strokes.is_empty());
    }
    pub(super) fn cancelled(&mut self, target: SourceTarget, stroke: StrokeId) {
        if let Some(strokes) = self.sent.get_mut(&target) {
            strokes.retain(|sent| *sent != stroke);
            if strokes.is_empty() { self.sent.remove(&target); }
        }
        if !self.sent.contains_key(&target) {
            self.contexts.remove(&target);
            self.freezes.remove(&target);
            if !self.rewind_capable { self.ended.insert(target); }
        }
    }
    fn targets(&self) -> BTreeSet<SourceTarget> {
        self.restoring.keys().chain(self.sent.keys()).copied().chain(self.reported.keys().copied().filter(|target| !self.ended.contains(target))).collect()
    }
    fn refreshing(&self, target: SourceTarget) -> bool {
        self.refresh.as_ref().is_some_and(|refresh| refresh.roots.iter().any(|(refreshed, _, _)| *refreshed == target))
    }
    fn holds(&self, target: SourceTarget) -> bool {
        self.restoring.contains_key(&target) || self.refresh.as_ref().is_some_and(|refresh| !refresh.submitted && refresh.roots.iter().any(|(refreshed, _, _)| *refreshed == target))
            || self.waiting.iter().any(|waiter| waiter.boundary.as_ref().is_some_and(|boundary| boundary.targets.contains(&target)))
    }
}

fn calibrated(period_ns: u64) -> u32 {
    DISPLAY_RATES.into_iter().rev().find(|&hertz| u64::from(hertz) * period_ns * 7 <= 8_000_000_000).unwrap_or(DISPLAY_RATES[0])
}

fn wet_batch(batch: &DabBatch) -> bool {
    batch.kind == DabBatchKind::Persistent && batch.dab_count > 0 && batch.style.execution == BrushExecution::Watercolor
}

fn failure<'a>(roots: impl IntoIterator<Item = &'a RasterRevision>) -> Option<WetCaptureError> {
    let mut failed = None;
    for failure in roots.into_iter().flat_map(RasterRevision::failures) {
        if failure.stopped() { return Some(WetCaptureError::RendererStopped); }
        failed.get_or_insert(failure);
    }
    failed.map(|failure| WetCaptureError::Failed(failure.to_string()))
}

pub(super) fn handoff_failure(navigation: &[(SourceTarget, RasterRevision)]) -> Option<DocumentError> {
    let failed: Vec<_> = navigation.iter().filter_map(|(target, root)| Some((*target, failure([root])?))).collect();
    let &(target, _) = failed.first()?;
    Some(if failed.iter().any(|(_, cause)| *cause == WetCaptureError::RendererStopped) { DocumentError::RendererStopped } else { DocumentError::WetLayer(target) })
}

pub fn written_paint(edit: &Edit, targets: &mut BTreeSet<SourceTarget>) {
    match edit {
        Edit::Batch(edits) => for edit in edits { written_paint(edit, targets) },
        Edit::SetRaster { target: target @ SourceTarget::Paint(_), .. } => { targets.insert(*target); }
        Edit::Paint(change) => { targets.insert(SourceTarget::Paint(change.handle)); }
        _ => {}
    }
}

impl<B: CanvasRenderer> CanvasEngine<B> {
    pub fn is_wet(&self) -> bool {
        !self.wet.targets().is_empty()
    }

    pub fn wet_generation(&self) -> u64 {
        self.wet.generation
    }

    pub fn wet_washes(&self) -> Vec<(SourceTarget, Option<StrokeId>)> {
        self.wet.targets().into_iter().map(|target| (target, self.wet.sent.get(&target).and_then(|strokes| strokes.first().copied()))).collect()
    }

    pub fn history_waits_for_wet(&self) -> bool {
        self.wet.history_waits_for_refresh() || !self.wet.waiting.is_empty()
    }

    pub fn wet_refresh_pending(&self) -> bool {
        self.wet.refresh.is_some() || !self.wet.waiting.is_empty()
    }

    pub fn hold_wet_refreshes(&mut self, held: bool) {
        self.wet.held = held;
    }

    pub fn take_wet_refusals(&mut self) -> Vec<SourceTarget> {
        std::mem::take(&mut self.wet.refusals)
    }

    pub fn request_wet_capture(&mut self, targets: Option<&[SourceTarget]>, snapshot: Option<u64>) -> Result<Option<WetCapture>, DocumentError> {
        self.add_wet_waiter(targets.map(|targets| targets.iter().copied().collect()), snapshot, Ending::Keep)
    }

    pub fn request_ending_capture(&mut self, writes: Option<&[SourceTarget]>, reads: &[SourceTarget]) -> Result<Option<WetCapture>, DocumentError> {
        let (scope, ending) = match writes {
            None => (None, Ending::All),
            Some(writes) => (Some(writes.iter().chain(reads).copied().collect()), Ending::Only(writes.iter().copied().collect())),
        };
        self.add_wet_waiter(scope, None, ending)
    }

    fn add_wet_waiter(&mut self, scope: Option<BTreeSet<SourceTarget>>, snapshot: Option<u64>, ending: Ending) -> Result<Option<WetCapture>, DocumentError> {
        let input = self.input.len();
        if input == 0 && self.active_wet_stroke(scope.as_ref()).is_none() && self.boundary_targets(scope.as_ref()).is_empty() { return Ok(None); }
        self.wet.issued += 1;
        let capture = WetCapture(self.wet.issued);
        self.wet.waiting.push(Waiter { capture, input, scope, snapshot, ending, boundary: None });
        self.reach_wet_boundaries();
        self.advance_wet()?;
        Ok(Some(capture))
    }

    pub fn wet_capture(&self, capture: WetCapture) -> Option<Result<(), WetCaptureError>> {
        self.wet.completed.get(&capture).map(|result| result.as_ref().map(drop).map_err(Clone::clone))
    }

    pub fn take_wet_capture(&mut self, capture: WetCapture) -> Option<Result<Option<ArtworkCapture>, WetCaptureError>> {
        self.wet.completed.remove(&capture)
    }

    pub fn cancel_wet_capture(&mut self, capture: WetCapture) {
        self.wet.waiting.retain(|waiter| waiter.capture != capture);
        if let Some(refresh) = &mut self.wet.refresh { refresh.waiters.retain(|waiter| waiter.capture != capture); }
        self.wet.completed.remove(&capture);
    }

    pub fn refresh_flowing_wet(&mut self, interval: std::time::Duration) -> Result<(), DocumentError> {
        if self.wet.held || self.wet_refresh_pending() || self.stamp_journal.has_unpublished() || self.wet.changed_at.is_some_and(|at| at.elapsed() < interval) { return Ok(()); }
        let targets: Vec<_> = self.wet.reported.keys().copied().filter(|target| !self.wet.ended.contains(target) && self.wet_ready(*target)).map(|target| (target, false)).collect();
        self.issue_wet_refresh(targets, Vec::new())
    }

    pub fn settle_wet(&mut self) -> Result<(), DocumentError> {
        self.editor.settle_refreshes()?;
        self.settle_wet_refresh()?;
        self.advance_wet()
    }

    pub fn history_handoff(&self, redo: bool) -> Vec<SourceTarget> {
        let wet = self.wet.targets();
        let Some(edit) = self.editor.next_history_edit(redo).filter(|_| !wet.is_empty()) else { return Vec::new() };
        let mut after = self.document().clone();
        if after.apply(edit.clone()).is_err() { return wet.into_iter().collect(); }
        wet.into_iter().filter(|target| after.target_raster(*target).map(|root| root.identity()) != self.document().target_raster(*target).map(|root| root.identity())).collect()
    }

    pub(super) fn navigation_handoff(&mut self, redo: bool) -> Result<(), DocumentError> {
        if let Some(error) = handoff_failure(&self.wet.navigation) {
            self.wet.navigation.clear();
            return Err(error);
        }
        if self.wet.navigation.iter().any(|(_, root)| self.wet.history_waits_for_root(root)) { return Err(DocumentError::InvalidLayerOperation(BUSY)); }
        self.wet.navigation.clear();
        let targets = self.history_handoff(redo);
        if targets.is_empty() { return Ok(()); }
        self.wet.handoffs.extend(targets.iter().copied());
        self.advance_wet()?;
        self.wet.navigation = self.wet.refresh.iter().flat_map(|refresh| &refresh.roots)
            .filter(|(target, _, end)| *end && targets.contains(target)).map(|(target, root, _)| (*target, root.clone())).collect();
        Err(DocumentError::InvalidLayerOperation(BUSY))
    }

    pub(super) fn require_handed_off(&mut self, targets: impl IntoIterator<Item = SourceTarget>) -> Result<(), DocumentError> {
        let wet = self.wet.targets();
        let Some(target) = targets.into_iter().find(|target| wet.contains(target)) else { return Ok(()) };
        self.wet.handoffs.insert(target);
        self.advance_wet()?;
        Err(DocumentError::WetLayer(target))
    }

    pub(super) fn require_edit_handed_off(&mut self, edit: &Edit) -> Result<(), DocumentError> {
        let mut targets = BTreeSet::new();
        written_paint(edit, &mut targets);
        self.require_handed_off(targets)
    }

    pub(super) fn wet_input_consumed(&mut self) {
        self.wet.pen_down = None;
        for waiter in &mut self.wet.waiting { waiter.input = waiter.input.saturating_sub(1); }
        self.reach_wet_boundaries();
    }

    pub(super) fn renderer_stopped(&mut self) {
        let (refreshing, recorded) = self.wet.refresh.take().map(|refresh| {
            let recorded = failure(refresh.roots.iter().map(|(_, root, _)| root));
            for (_, root, _) in &refresh.roots {
                let _ = root.fail(layer_core::raster::RasterFailure::Stopped("Renderer stopped before raster submission".into()));
            }
            (refresh.waiters, recorded)
        }).unwrap_or_default();
        let waiting = std::mem::take(&mut self.wet.waiting).into_iter().map(|waiter| {
            let recorded = waiter.boundary.as_ref().and_then(|boundary| failure(boundary.targets.iter().filter_map(|target| boundary.document.target_raster(*target))));
            (waiter, recorded)
        });
        for (waiter, recorded) in refreshing.into_iter().map(|waiter| (waiter, recorded.clone())).chain(waiting) {
            let result = match &waiter.boundary {
                Some(boundary) if boundary.targets.is_empty() => self.wet_snapshot(waiter.snapshot, waiter.boundary.as_ref(), &[]),
                _ => Err(recorded.unwrap_or(WetCaptureError::RendererStopped)),
            };
            self.wet.completed.insert(waiter.capture, result);
        }
        self.wet.restoring.clear();
        self.wet.painted.clear();
        self.wet.rewind_capable = false;
        self.wet.latest_up = None;
        self.wet.pen_down = None;
        let WetTargets { sent, contexts, reported, ended, handoffs, freezes, .. } = &mut self.wet;
        sent.clear();
        contexts.clear();
        reported.clear();
        ended.clear();
        handoffs.clear();
        freezes.clear();
        let _ = self.editor.settle_refreshes();
    }

    fn contact_wash(&self, event: &PenEvent) -> Option<(SourceTarget, Option<WashContext>)> {
        let key = (event.device_id, event.sequence);
        let settings = self.queued_contacts.front().filter(|(found, _, _)| *found == key).map_or(&self.settings, |(_, settings, _)| settings);
        let document = self.document();
        let target = if settings.retouch.is_some() { document.try_drawing_content() } else { document.try_drawing_target() }.ok()?;
        let erases = matches!(event.tool, ToolKind::Eraser) || event.flags.contains(SampleFlags::INVERTED) || settings.tool == StrokeTool::Eraser;
        if !matches!(target, SourceTarget::Paint(_)) || erases || settings.retouch.is_some()
            || settings.brush.execution != BrushExecution::Watercolor { return Some((target, None)); }
        let owner = document.target_owner(target).and_then(|owner| document.scene().occurrence(owner))?;
        let selection = document.working.selection.as_ref()
            .map(|selection| Arc::new(selection.translated(layer_core::offsets::point(document.target_offset(target).map(|v| -v)))));
        Some((target, Some(WashContext { paper: Some(document.paper_binding(target)), selection, alpha_locked: owner.alpha_locked })))
    }

    pub(super) fn contact_waits_for_refresh(&mut self, event: &PenEvent) -> Result<bool, DocumentError> {
        if event.phase != PenPhase::Down || event.flags.contains(SampleFlags::CORRECTION) || self.active_stroke.is_some() { return Ok(false); }
        let Some((target, context)) = self.contact_wash(event) else { return Ok(false) };
        let compatible = context.is_some_and(|context| self.wet.contexts.get(&target) == Some(&context));
        if compatible && self.wet.targets().contains(&target) {
            let contact = (event.device_id, event.sequence);
            let current = self.document().target_raster(target).unwrap().identity();
            if let Some(down) = &self.wet.pen_down
                && down.contact == contact && down.target == target && down.revision == current
            {
                return Ok(!down.submitted || self.wet.holds(target));
            }
            if self.wet.holds(target) {
                if self.wet.refresh.as_ref().is_some_and(|refresh| !refresh.submitted && refresh.roots.iter()
                    .any(|(id, root, end)| *id == target && !end && root.identity() == current)) {
                    self.editor.keep_wash_predecessor(target, current);
                    self.wet.pen_down = Some(PenDown { contact, target, revision: current, submitted: false });
                }
                return Ok(true);
            }
            if self.wet.latest_up == Some((target, current)) || (self.wet.reported.get(&target) == Some(&Some(current))
                && self.document().target_raster(target).is_some_and(|root| root.try_data().is_some_and(|data| data.is_ok()))) {
                self.editor.keep_wash_predecessor(target, current);
                return Ok(false);
            }
            let revision = RasterRevision::pending();
            let identity = revision.identity();
            self.editor.refresh_submitted_wash(target, current, revision)?;
            self.invalidate_live_edit();
            self.wet.pen_down = Some(PenDown { contact, target, revision: identity, submitted: false });
            return Ok(true);
        }
        if self.wet.holds(target) { return Ok(true); }
        if !self.wet.targets().contains(&target) { return Ok(false); }
        self.wet.handoffs.insert(target);
        self.advance_wet()?;
        Ok(true)
    }

    pub(super) fn active_restore(&mut self) {
        if let Some(active) = self.active_stroke.as_ref().filter(|active| active.wet_submitted) {
            self.restore_rasters.retain(|(target, _)| *target != active.target);
            self.wet.expect_restore(active.target, active.before.identity());
            self.wet.cancelled(active.target, active.id);
            self.restore_rasters.push((active.target, active.before.clone()));
        }
    }

    pub(super) fn presented(&mut self, presentation_ns: u64) {
        let display = &mut self.wet.display;
        if let Some(interval) = display.presented.replace(presentation_ns).and_then(|last| presentation_ns.checked_sub(last)).filter(|interval| *interval > 0) {
            if display.intervals.len() == DISPLAY_INTERVALS { display.intervals.pop_front(); }
            display.intervals.push_back(interval);
        }
        if display.intervals.len() < DISPLAY_INTERVALS { return; }
        let mut intervals: Vec<_> = display.intervals.iter().copied().collect();
        intervals.sort_unstable();
        display.estimated = Some(calibrated(intervals[DISPLAY_INTERVALS / 2]));
        self.send_display_rate();
    }

    pub fn set_display_period(&mut self, period_ns: Option<u64>) {
        self.wet.display.reported = period_ns.filter(|period| *period > 0).map(calibrated);
        self.send_display_rate();
    }

    fn send_display_rate(&mut self) {
        let display = &mut self.wet.display;
        let Some(hertz) = display.reported.or(display.estimated) else { return };
        if display.hertz.replace(hertz) != Some(hertz) { self.backend.set_display_rate(hertz); }
    }

    pub fn display_rate(&self) -> Option<u32> { self.wet.display.hertz }

    pub fn set_watercolor_evaporation(&mut self, evaporation: f32) {
        if self.watercolor_evaporation().to_bits() != evaporation.to_bits() {
            self.wet.evaporation = Some(evaporation);
            self.backend.set_watercolor_evaporation(evaporation);
        }
    }

    pub fn watercolor_evaporation(&self) -> f32 {
        self.wet.evaporation.unwrap_or(1.0)
    }

    pub(super) fn poll_wet(&mut self) -> Result<(), DocumentError> {
        let layer_render::WetStatus { wet, dropped, quiet, unowned, restores } = self.backend.wet_status();
        let WetTargets { sent, contexts, reported, ended, .. } = &mut self.wet;
        *reported = wet.into_iter().map(|w| (w.target, w.current_capture)).collect();
        for (target, stroke) in dropped {
            ended.remove(&target);
            if let Some(strokes) = sent.get_mut(&target) { strokes.retain(|sent| *sent > stroke); }
        }
        let document = self.editor.document();
        ended.retain(|target| document.target_raster(*target).is_some());
        sent.retain(|target, strokes| !strokes.is_empty() && document.target_raster(*target).is_some());
        contexts.retain(|target, _| sent.contains_key(target));
        self.wet.rewind_capable = restores.is_some();
        for restore in restores.into_iter().flatten() { self.wet.acknowledge(restore); }
        let wet = self.wet.targets();
        for (target, freeze) in quiet.into_iter().filter(|(target, _)| wet.contains(target)) {
            let newest = self.wet.freezes.entry(target).or_insert(freeze);
            *newest = (*newest).max(freeze);
        }
        self.wet.freezes.retain(|target, _| wet.contains(target));
        self.refuse_unowned(unowned)?;
        self.reach_wet_boundaries();
        self.settle_wet()
    }

    fn refuse_unowned(&mut self, targets: Vec<SourceTarget>) -> Result<(), DocumentError> {
        let mut failed = false;
        for target in targets {
            self.wet.sent.remove(&target);
            self.wet.contexts.remove(&target);
            self.wet.freezes.remove(&target);
            self.wet.ended.insert(target);
            if let Some(root) = self.document().target_raster(target).filter(|root| root.try_data().is_none() && !self.wet.refreshing(target)) {
                failed |= root.publish(Err(DocumentError::WetLayer(target).to_string())).is_ok();
            }
            if self.active_stroke.as_ref().is_some_and(|active| active.target == target) { self.cancel_active(); }
            if self.transform_preview.as_ref().is_some_and(|preview| preview.contains(target)) {
                self.transform_preview = None;
            }
            self.wet.refusals.push(target);
        }
        if failed { self.recover_failed_rasters()?; }
        Ok(())
    }

    fn boundary_targets(&self, scope: Option<&BTreeSet<SourceTarget>>) -> BTreeSet<SourceTarget> {
        let mut targets = self.wet.targets();
        targets.extend(self.active_stroke.iter().filter(|active| active.style.execution == BrushExecution::Watercolor).map(|active| active.target));
        targets.extend(self.batches.iter().filter(|batch| wet_batch(batch)).map(|batch| batch.target));
        targets.retain(|target| matches!(target, SourceTarget::Paint(_)) && self.document().target_raster(*target).is_some()
            && scope.is_none_or(|scope| scope.contains(target)));
        targets
    }

    fn wet_boundary_settled(&self) -> bool {
        self.pending_up.is_none() && !self.raster_edit_pending()
    }

    fn active_wet_stroke(&self, scope: Option<&BTreeSet<SourceTarget>>) -> Option<SourceTarget> {
        self.active_stroke.as_ref().filter(|active| active.style.execution == BrushExecution::Watercolor || self.wet.targets().contains(&active.target))
            .map(|active| active.target).filter(|target| scope.is_none_or(|scope| scope.contains(target)))
    }

    pub(super) fn reach_wet_boundaries(&mut self) {
        if !self.wet_boundary_settled() { return; }
        for index in 0..self.wet.waiting.len() {
            let waiter = &self.wet.waiting[index];
            if waiter.input > 0 || waiter.boundary.is_some() || self.active_wet_stroke(waiter.scope.as_ref()).is_some() { continue; }
            let boundary = Boundary { document: self.document().clone(), checkpoint: self.checkpoint(), context: self.evaluation_context(&self.document().artwork),
                targets: self.boundary_targets(waiter.scope.as_ref()) };
            self.wet.waiting[index].boundary = Some(boundary);
        }
    }

    fn wet_snapshot(&self, snapshot: Option<u64>, boundary: Option<&Boundary>, roots: &[(SourceTarget, RasterRevision, bool)]) -> Result<Option<ArtworkCapture>, WetCaptureError> {
        let (Some(session_generation), Some(boundary)) = (snapshot, boundary) else { return Ok(None) };
        let mut document = boundary.document.clone();
        for (target, root, _) in roots.iter().filter(|(target, ..)| boundary.targets.contains(target)) {
            let SourceTarget::Paint(handle) = *target else { continue };
            if let Some(source) = document.artwork.paint.get_mut(handle) { source.raster = root.clone(); }
        }
        if document.artwork == self.document().artwork { document.revision = self.document().revision; }
        self.editor.capture_from(session_generation, boundary.context.clone(), &document, boundary.checkpoint).map(Some).map_err(|error| WetCaptureError::Failed(error.to_string()))
    }

    fn settle_wet_refresh(&mut self) -> Result<(), DocumentError> {
        if !self.wet.refresh.as_ref().is_some_and(|refresh| refresh.roots.iter().all(|(_, root, _)| root.failed() || root.host_backed())) {
            return Ok(());
        }
        let refresh = self.wet.refresh.take().unwrap();
        let recorded = failure(refresh.roots.iter().map(|(_, root, _)| root));
        let cause = if recorded == Some(WetCaptureError::RendererStopped) { recorded } else { refresh.error.map(WetCaptureError::Failed).or(recorded) };
        let settled = match &cause {
            Some(_) => self.recover_failed_rasters().map(drop),
            None => self.editor.settle_refreshes(),
        };
        for waiter in refresh.waiters {
            let result = match (&cause, &settled) {
                (Some(cause), _) => Err(cause.clone()),
                (None, Err(error)) => Err(WetCaptureError::Failed(error.to_string())),
                (None, Ok(())) => self.wet_snapshot(waiter.snapshot, waiter.boundary.as_ref(), &refresh.roots),
            };
            self.wet.completed.insert(waiter.capture, result);
        }
        settled
    }

    fn wet_ready(&self, target: SourceTarget) -> bool {
        matches!(target, SourceTarget::Paint(_))
            && self.document().target_raster(target).is_some_and(|root| root.host_backed())
            && !self.wet.restoring.contains_key(&target)
            && self.wet.pen_down.as_ref().is_none_or(|down| down.target != target)
            && self.active_stroke.as_ref().is_none_or(|active| active.target != target)
            && !self.batches.iter().any(|batch| batch.target == target)
            && !self.restore_rasters.iter().any(|(restored, _)| *restored == target)
            && !(self.rebuild_completed && self.completed_stroke.as_ref().is_some_and(|stroke| stroke.target == target))
    }

    fn advance_wet(&mut self) -> Result<(), DocumentError> {
        if self.wet.refresh.is_some() || self.stamp_journal.has_unpublished() { return Ok(()); }
        let wet = self.wet.targets();
        self.wet.handoffs.retain(|target| wet.contains(target));
        let mut ready = Vec::new();
        let mut targets = BTreeMap::new();
        for waiter in std::mem::take(&mut self.wet.waiting) {
            let Some(boundary) = &waiter.boundary else { self.wet.waiting.push(waiter); continue };
            let live: Vec<_> = boundary.targets.intersection(&wet).copied().filter(|target| self.document().target_raster(*target).is_some()).collect();
            if let Some(cause) = failure(live.iter().filter_map(|target| self.document().target_raster(*target))) {
                self.wet.completed.insert(waiter.capture, Err(cause));
            } else if live.is_empty() {
                let result = self.wet_snapshot(waiter.snapshot, waiter.boundary.as_ref(), &[]);
                self.wet.completed.insert(waiter.capture, result);
            } else if live.iter().all(|target| self.wet_ready(*target)) {
                for target in live {
                    let end = waiter.ending.ends(target) || self.wet.freezes.contains_key(&target) || self.wet.handoffs.contains(&target);
                    *targets.entry(target).or_default() |= end;
                }
                ready.push(waiter);
            } else {
                self.wet.waiting.push(waiter);
            }
        }
        if !ready.is_empty() { return self.issue_wet_refresh(targets.into_iter().collect(), ready); }
        let mut ending: Vec<_> = self.wet.handoffs.iter().copied().filter(|target| self.wet_ready(*target)).map(|target| (target, true)).collect();
        if !self.wet.held && self.wet.waiting.is_empty() {
            ending.extend(self.wet.freezes.keys().copied()
                .filter(|target| !self.wet.handoffs.contains(target) && self.wet_ready(*target)).map(|target| (target, true)));
        }
        self.issue_wet_refresh(ending, Vec::new())
    }

    fn issue_wet_refresh(&mut self, targets: Vec<(SourceTarget, bool)>, waiters: Vec<Waiter>) -> Result<(), DocumentError> {
        if targets.is_empty() { return Ok(()); }
        let mut roots = Vec::new();
        let mut error = None;
        for (target, end) in targets {
            let expected = self.document().target_raster(target).unwrap().identity();
            let revision = RasterRevision::pending();
            if let Err(cause) = self.editor.refresh_raster(target, expected, revision.clone()) { error = Some(cause.to_string()); break; }
            self.invalidate_live_edit();
            if end {
                if self.wet.rewind_capable { self.editor.keep_wash_predecessor(target, revision.identity()); }
                self.backend.end_wash(target, revision.identity());
            }
            roots.push((target, revision, end));
        }
        if roots.is_empty() {
            let cause = error.unwrap_or_default();
            self.wet.completed.extend(waiters.into_iter().map(|waiter| (waiter.capture, Err(WetCaptureError::Failed(cause.clone())))));
            return Ok(());
        }
        self.wet.refresh = Some(WetRefresh { roots, waiters, error, submitted: false });
        self.wet.changed_at = Some(web_time::Instant::now());
        Ok(())
    }
}
