use super::*;
use layer_render::FrameDemand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input { FrameSlot, Decode, Compile, Gpu, Name, Residency }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outstanding { Runnable, Blocked(Input) }
impl Outstanding {
    pub(crate) fn either(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        if second == Some(Self::Runnable) { second } else { first.or(second) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Allowance { Fresh, Spent }

#[derive(Clone)]
pub(crate) enum Producer { Compile(Arc<compile::Needs>), Texture(AssetId), Declaration(u64), Gpu(submission::Submission), Decode(Arc<[crate::object_image_mips::DecodeKey]>), Class(Input) }
impl Producer {
    fn input(&self) -> Input {
        match self { Self::Compile(_) | Self::Texture(_) => Input::Compile, Self::Declaration(_) => Input::Name, Self::Gpu(_) => Input::Gpu, Self::Decode(_) => Input::Decode, Self::Class(input) => *input }
    }
    fn pending(&self, r: &WgpuRasterizer) -> bool {
        match self {
            Self::Compile(needs) => !needs.ready() && r.compilation.check().is_ok(),
            Self::Texture(id) => r.texture_pending(id),
            Self::Declaration(published) => r.raster_declarations() == *published,
            Self::Gpu(submission) => {
                if let Some(wake) = &r.preparation_wake { r.device.on_next_completion(wake); }
                submission.pending()
            },
            Self::Decode(keys) => keys.iter().any(|key| r.decoding(key)),
            Self::Class(input) => r.waits_on(*input),
        }
    }
}
impl PartialEq for Producer {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Compile(first), Self::Compile(second)) => Arc::ptr_eq(first, second),
            (Self::Texture(first), Self::Texture(second)) => first == second,
            (Self::Declaration(first), Self::Declaration(second)) => first == second,
            (Self::Gpu(first), Self::Gpu(second)) => first.same(second),
            (Self::Decode(first), Self::Decode(second)) => Arc::ptr_eq(first, second),
            (Self::Class(first), Self::Class(second)) => first == second,
            _ => false,
        }
    }
}
impl Eq for Producer {}
impl std::fmt::Debug for Producer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_tuple("Producer").field(&self.input()).finish() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UnitWait { Ready(Allowance), Reclaim(crate::residency::Blocked, Allowance), Input(Producer, Allowance), Parked(crate::residency::Blocked), End(Option<GpuRasterError>) }
impl Default for UnitWait {
    fn default() -> Self { Self::Ready(Allowance::Fresh) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting(crate::residency::Blocked);
impl Waiting {
    pub(crate) fn error(need: crate::residency::Blocked) -> GpuRasterError { GpuRasterError::Waiting(Self(need)) }
    pub(crate) fn need(&self) -> &crate::residency::Blocked { &self.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn { Enter(Allowance), Sleep(Input), Dormant, Deliver }

impl UnitWait {
    pub(crate) fn refused(need: crate::residency::Blocked, allowance: Allowance) -> Self {
        match Self::parked(need, allowance) {
            Self::Parked(need) if need.class().required() => Self::End(None),
            wait => wait,
        }
    }
    pub(crate) fn parked(need: crate::residency::Blocked, allowance: Allowance) -> Self {
        match need.waiting() {
            Some(_) if need.external() => Self::Reclaim(need, allowance),
            Some(_) if allowance == Allowance::Fresh => Self::Reclaim(need, Allowance::Spent),
            _ => Self::Parked(need),
        }
    }
    pub(crate) fn input(producer: Producer) -> Self { Self::Input(producer, Allowance::Fresh) }
    pub(crate) fn pending(error: &GpuRasterError, producer: Producer) -> Self {
        match error { GpuRasterError::Waiting(waiting) => Self::parked(waiting.need().clone(), Allowance::Fresh), _ => Self::input(producer) }
    }
    pub(crate) fn naming(&self) -> bool { matches!(self, Self::Input(Producer::Declaration(_), _)) }
    pub(crate) fn refusing(&self) -> bool { matches!(self, Self::Reclaim(..) | Self::Parked(_) | Self::End(_)) }
    pub(crate) fn need(&self) -> Option<&crate::residency::Blocked> { match self { Self::Reclaim(need, _) | Self::Parked(need) => Some(need), _ => None } }
    pub(crate) fn ended(&self) -> Option<GpuRasterError> {
        match self { Self::End(error) => Some(error.clone().unwrap_or(GpuRasterError::StrokeMemory)), _ => None }
    }
    pub(crate) fn observe(&self, r: &WgpuRasterizer) -> Turn { self.observe_with(r, r.preparation_wake.as_ref()) }
    pub(crate) fn observe_with(&self, r: &WgpuRasterizer, wake: Option<&crate::residency::Wake>) -> Turn {
        match self {
            Self::Ready(allowance) => Turn::Enter(*allowance),
            Self::Reclaim(need, _) if need.waiting().is_some_and(|batch| batch.pending_with(wake)) => Turn::Sleep(Input::Residency),
            Self::Reclaim(_, allowance) => Turn::Enter(*allowance),
            Self::Input(producer, _) if producer.pending(r) => Turn::Sleep(producer.input()),
            Self::Input(_, allowance) => Turn::Enter(*allowance),
            Self::Parked(need) => {
                let releasable = wake.is_none_or(|wake| r.device.on_release(need, wake));
                if releasable && need.gained() && need.fits() { Turn::Enter(Allowance::Spent) } else { Turn::Dormant }
            },
            Self::End(_) => Turn::Deliver,
        }
    }
    pub(crate) fn demand(&self, r: &WgpuRasterizer) -> Option<Outstanding> {
        match self.observe(r) {
            Turn::Enter(_) | Turn::Deliver => Some(Outstanding::Runnable),
            Turn::Sleep(input) => Some(Outstanding::Blocked(input)),
            Turn::Dormant => None,
        }
    }
    pub(crate) fn eligible(&self, r: &WgpuRasterizer) -> Option<Allowance> {
        match self.observe(r) { Turn::Enter(allowance) => Some(allowance), _ => None }
    }
}

pub(crate) struct Delivery<T> { rx: std::sync::mpsc::Receiver<Result<T, GpuRasterError>>, held: std::cell::RefCell<Option<Result<T, GpuRasterError>>>, loss: Arc<crate::pipeline_device::DeviceLoss> }
impl<T> Delivery<T> {
    pub(crate) fn channel(loss: &Arc<crate::pipeline_device::DeviceLoss>) -> (std::sync::mpsc::Sender<Result<T, GpuRasterError>>, Self) {
        let (tx, rx) = std::sync::mpsc::channel();
        (tx, Self::from_receiver(rx, loss))
    }
    pub(crate) fn from_receiver(rx: std::sync::mpsc::Receiver<Result<T, GpuRasterError>>, loss: &Arc<crate::pipeline_device::DeviceLoss>) -> Self {
        Self { rx, held: std::cell::RefCell::new(None), loss: loss.clone() }
    }
    pub(crate) fn arrived(&self) -> bool {
        let mut held = self.held.borrow_mut();
        if held.is_none() {
            *held = match self.rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => self.loss.error().cloned().map(Err),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(self.loss.error().cloned().unwrap_or_else(|| GpuRasterError::WaitFailed("The GPU reply was abandoned".into())))),
            };
        }
        held.is_some()
    }
    pub(crate) fn take(&self) -> Option<Result<T, GpuRasterError>> {
        if !self.arrived() { return None; }
        self.held.borrow_mut().take()
    }
}

impl WgpuRasterizer {
    #[cfg(test)]
    pub(crate) fn outstanding_terms(&self) -> Vec<(&'static str, Outstanding)> {
        let mut terms = Vec::new();
        self.visit_outstanding(|term, state| { terms.push((term, state)); std::ops::ControlFlow::Continue(()) });
        terms
    }
    fn visit_outstanding(&self, mut visit: impl FnMut(&'static str, Outstanding) -> std::ops::ControlFlow<()>) -> bool {
        use std::ops::ControlFlow;
        use Outstanding::{Blocked, Runnable};
        if self.wash_work.is_some() {
            if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
            let ready = self.wash_drain_ready();
            return visit("settling", if ready { Runnable } else { Blocked(Input::Gpu) }).is_break();
        }
        let held = self.held_frame.is_some();
        let restore = self.restore_preparation();
        let display_selection = || self.pending_display_selection.as_ref().and_then(|(_, wait)| wait.demand(self));
        let settling = || self.settling.as_ref().map(|pending| if !self.settling_ready() { Blocked(Input::Gpu) }
            else if self.retouch.as_ref().is_some_and(|retouch| retouch.heal_pending()) || self.stamp.merge_pending() || pending.capture.as_ref().is_some_and(|capture| !capture.complete()) { Runnable }
            else { Outstanding::either(self.held_frame.as_ref().and_then(|wait| wait.demand(self)), restore).unwrap_or(Runnable) });
        let display_retention = || if self.retention_above_grant() || self.reclaim_due() || self.victims_marked() { Some(Runnable) }
            else { self.memory.reclaim_unanswered().then_some(Blocked(Input::Residency)) };
        let mut emit = |term: &'static str, state: Option<Outstanding>| -> ControlFlow<()> {
            let Some(state) = state else { return ControlFlow::Continue(()); };
            let allowed = !held || state != Runnable || matches!(term, "held frame" | "display selection" | "settling" | "display retention" | "startup" | "regions");
            if allowed { visit(term, state) } else { ControlFlow::Continue(()) }
        };
        if !held && restore.is_some() {
            return (|| -> ControlFlow<()> {
                emit("display selection", display_selection())?;
                emit("restore preparation", restore)?;
                emit("settling", settling())?;
                emit("display retention", display_retention())
            })().is_break();
        }
        let mut decode_waiting = None;
        let mut gated = |pending: bool| pending.then(|| {
            if *decode_waiting.get_or_insert_with(|| self.image_decode_waiting()) { Blocked(Input::Decode) } else { Runnable }
        });
        let mut objects = None;
        let mut scene_objects = || *objects.get_or_insert_with(|| self.scene.as_deref().and_then(|scene| scene.objects_outstanding(self)));
        (|| -> ControlFlow<()> {
            emit("held frame", self.held_frame.as_ref().and_then(|wait| wait.demand(self)))?;
            emit("display selection", display_selection())?;
            emit("selection previews", self.selection_previews_outstanding())?;
            emit("fill preview", self.fill_preview_outstanding())?;
            emit("held decode results", self.held_result_ready().then_some(Runnable))?;
            emit("fill edges", self.fill_edges_preflight.as_ref().and_then(|state| state.demand(self)))?;
            emit("bake preflight", self.bake_preflight.as_ref().filter(|state| state.pending())
                .map(|state| if state.waiting() { Blocked(Input::Decode) } else { Runnable }))?;
            emit("restore preparation", restore)?;
            emit("effect analysis", self.analysis_dirty.then_some(Runnable))?;
            emit("transform damage", (!self.transform_damage.is_empty()).then_some(Runnable))?;
            emit("document damage", (!self.document_damage.is_empty()).then_some(Runnable))?;
            emit("settling", settling())?;
            emit("retouch sources", self.retouch.as_ref().and_then(|retouch| Outstanding::either(retouch.refused_room(self),
                gated(retouch.pending()).map(|state| if retouch.compiled() { state } else { Blocked(Input::Compile) }))))?;
            emit("navigator", self.navigator.outstanding(self).map(|state| match scene_objects() { Some(Blocked(input)) => Blocked(input), _ => state }))?;
            emit("floor", crate::scene::scale::Floor::demand(self))?;
            emit("raster names", self.scale_display.as_ref().is_some_and(|cache| cache.waiting_for_name(self)).then_some(Blocked(Input::Name)))?;
            emit("transform sources", self.transform_preview.as_ref().and(self.transform_sources.as_ref()).and_then(|wait| wait.demand(self)))?;
            emit("transform standby", self.moving_pixels.as_ref().filter(|_| self.transform_preview.is_none())
                .and(self.transform_sources.as_ref()).and_then(|wait| wait.demand(self)))?;
            emit("moving images", self.moving_images_outstanding())?;
            emit("decodes", gated(self.moving_decode.as_ref().is_some_and(|(_, queue)| queue.pending())))?;
            emit("objects", if self.moving_layer.is_none() { scene_objects() } else { None })?;
            emit("display", self.scale_display.as_ref().and_then(|cache| cache.outstanding(self)))?;
            emit("display retention", display_retention())?;
            emit("paper shade", self.paper_shade_work_pending().then_some(Runnable))?;
            emit("startup", self.startup_outstanding())?;
            emit("regions", self.regions_outstanding())?;
            emit("pen-down tiles", self.pen_down_warm_due().then_some(Runnable))?;
            emit("liquify sources", self.liquify_sources_due().then_some(Runnable))?;
            emit("watercolor", self.wet.demand())?;
            emit("stamp display", self.stamp.display_dirty().then_some(Runnable))?;
            emit("stamp backing", self.stamp.backing_pending().then_some(Blocked(Input::Name)))
        })().is_break()
    }
    pub(crate) fn moving_images_outstanding(&self) -> Option<Outstanding> {
        let images = &self.moving_images;
        if images.published() || images.buildable(|source, coordinate, format| self.mip_source_resident(source, coordinate, format)) {
            return Some(Outstanding::Runnable);
        }
        if !(self.moving_images_waiting || images.pending()) { return None; }
        if self.image_decode_waiting() { return Some(Outstanding::Blocked(Input::Decode)); }
        Some(Outstanding::Runnable)
    }
    pub(crate) fn waits_on(&self, input: Input) -> bool {
        match input {
            Input::Decode => self.image_decode_waiting(),
            Input::Compile => self.scene.as_deref().is_some_and(scene::Scene::compiling),
            Input::Name | Input::FrameSlot | Input::Gpu | Input::Residency => true,
        }
    }
    fn fill_preview_outstanding(&self) -> Option<Outstanding> {
        let fill = self.fill_preview.as_ref()?;
        let key = fill.key();
        if self.fill_preview_drawn() != Some(key) {
            return self.fill_edges_preflight.as_ref().filter(|state| state.pending() && state.serves(fill)).map_or(Some(Outstanding::Runnable), |state| state.demand(self));
        }
        let (_, receipt) = self.fill_preview_shown.as_ref()?;
        Producer::Gpu(receipt.clone()).pending(self).then_some(Outstanding::Blocked(Input::Gpu))
    }
    pub(crate) fn fill_preview_in_flight(&self) -> bool {
        self.fill_preview_shown.as_ref().is_some_and(|(_, receipt)| receipt.pending())
    }
    pub(crate) fn wakes(&self, input: Input) -> bool {
        self.preparation_can_wake() && (input != Input::Gpu || self.gpu_awaited()) && (input != Input::Compile || self.compilation.check().is_ok())
    }
    fn gpu_awaited(&self) -> bool {
        self.gpu_results_pending() || self.restore_awaits_gpu() || self.fill_edges_preflight.as_ref().is_some_and(scene::fill_edges::FillEdgesPreflight::awaits_gpu)
    }
    pub(crate) fn frame_slot_blocked(&self) -> bool { !self.can_submit() && self.wakes(Input::FrameSlot) }
    fn term_unwoken(&self, slot: bool, term: &'static str, state: Outstanding) -> bool {
        match state {
            Outstanding::Runnable => !slot || term == "settling" || term == "stamp display",
            Outstanding::Blocked(input) => !self.wakes(input),
        }
    }
    #[cfg(test)]
    fn unwoken(&self) -> Vec<(&'static str, Outstanding)> {
        let slot = self.frame_slot_blocked();
        let mut terms = Vec::new();
        self.visit_outstanding(|term, state| {
            if self.term_unwoken(slot, term, state) { terms.push((term, state)); }
            std::ops::ControlFlow::Continue(())
        });
        terms
    }
    pub(crate) fn frame_work(&self) -> bool {
        self.frame_work_filtered(|_| true)
    }
    fn frame_work_filtered(&self, include: impl Fn(&'static str) -> bool) -> bool {
        let slot = self.frame_slot_blocked();
        self.visit_outstanding(|term, state| {
            if include(term) && self.term_unwoken(slot, term, state) {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
    }
    pub fn completion_edge(&self) -> bool {
        let Some(wake) = self.preparation_wake.as_ref().filter(|_| self.gpu_results_pending()) else { return false; };
        self.device.on_next_completion(wake) != self.observed_completions.load(std::sync::atomic::Ordering::Acquire) && self.frame_results_ready()
    }
    fn frame_results_ready(&self) -> bool {
        self.color_sample_ready() || self.selection_paint_ready() || self.region_results_awaited()
            || self.filter_previews_ready() || self.effect_validation_pending() || self.brush_stamp_ready()
    }
    fn demand_with(&self, include_worker_work: bool) -> FrameDemand {
        let include = |term: &'static str| include_worker_work || !matches!(term, "held decode results" | "decodes");
        if include_worker_work && (self.region_step_runnable() || self.completion_edge()) { return FrameDemand::Work; }
        if self.frame_work_filtered(include) { return FrameDemand::Work; }
        if self.scene_tiers.display.settle() && self.frame_work_filtered(include) { return FrameDemand::Work; }
        #[cfg(debug_assertions)]
        self.assert_blocked_inputs_outstanding();
        if self.frame_slot_blocked() { return FrameDemand::Wait; }
        self.presentation_due().into_iter().chain(self.wet.quiet_due()).min().map_or(FrameDemand::Wait, FrameDemand::WaitUntil)
    }
    pub(crate) fn frame_demand(&self) -> FrameDemand { self.demand_with(true) }
    pub fn host_frame_demand(&self) -> FrameDemand { self.demand_with(false) }
    #[cfg(debug_assertions)]
    fn assert_blocked_inputs_outstanding(&self) {
        let decodes = self.moving_decode.as_ref().is_some_and(|(_, queue)| queue.pending())
            || self.bake_preflight.as_ref().is_some_and(|state| state.waiting()) || !self.source_results.is_empty();
        let gpu = self.gpu_awaited();
        let mut lost = Vec::new();
        self.visit_outstanding(|term, state| {
            let missing = match state {
                Outstanding::Blocked(Input::Decode) => !decodes,
                Outstanding::Blocked(Input::Gpu) => !gpu,
                _ => false,
            };
            if missing { lost.push((term, state)); }
            std::ops::ControlFlow::Continue(())
        });
        debug_assert!(lost.is_empty(), "an idle renderer waits on inputs that are not outstanding: {lost:?}");
    }
    pub fn frame_preparation_pending(&self) -> bool {
        self.region_step_runnable() || self.visit_outstanding(|_, _| std::ops::ControlFlow::Break(()))
    }
    pub fn settled(&self) -> bool { self.can_submit() && !self.frame_preparation_pending() }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct DemandAudit {terms:Vec<(&'static str,Outstanding)>,counts:Option<crate::test_support::PassCounts>,submissions:u64,idle:usize}
#[cfg(test)]
impl DemandAudit {
    pub(crate) fn begin(&mut self,r:&WgpuRasterizer) {
        self.terms=r.unwoken();
        self.counts=Some(crate::test_support::PassCounts::snapshot());self.submissions=r.metrics.submissions;
    }
    pub(crate) fn end(&mut self,r:&WgpuRasterizer,context:std::fmt::Arguments<'_>) {
        let counts=crate::test_support::PassCounts::snapshot().delta(self.counts.take().expect("an audited frame begins"));
        let attempted=counts.destination_units!=0 || counts.destination_admissions!=0 || counts.destination_wait_transitions!=0;
        let demanded=self.terms.iter().any(|(term,state)|matches!(*term,"display"|"navigator") && *state==Outstanding::Runnable);
        self.idle=if demanded && !attempted {self.idle+1}else {0};
        assert!(self.idle<2,"destinations reported Runnable but attempted no unit in two consecutive frames: {context}, terms={:?}, submissions={}, units={}, admissions={}, wait transitions={}",
            self.terms,r.metrics.submissions-self.submissions,counts.destination_units,counts.destination_admissions,counts.destination_wait_transitions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_parked_unit_whose_release_service_has_retired_sleeps_instead_of_entering() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.set_preparation_wake(Arc::new(|| {}));
        let need = r.scene_tiers.display.wanting(crate::residency::Class::Refinement, 1);
        r.device.poll_binding().retire_lost(|| {});
        assert_eq!(UnitWait::Parked(need).observe(&r), Turn::Dormant, "a retired release service granted a parked unit an attempt no released room backs");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_blocked_frame_slot_supersedes_an_overdue_held_picture_until_the_slot_opens() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.set_preparation_wake(Arc::new(|| {}));
        r.composite_revision = r.composite_revision.wrapping_add(1);
        r.presentation_released = web_time::Instant::now().checked_sub(crate::frame_pace::SETTLE_PRESENTATION * 2);
        let due = r.presentation_due().expect("a held picture names its settle deadline");
        assert!(due <= web_time::Instant::now());
        assert_eq!(r.host_frame_demand(), FrameDemand::WaitUntil(due), "an open frame slot acts on the overdue picture");
        r.background_ready.store(false, std::sync::atomic::Ordering::Release);
        assert!(r.frame_slot_blocked());
        assert_eq!(r.host_frame_demand(), FrameDemand::Wait, "the slot's completion wake, not the overdue deadline, wakes a renderer that cannot submit");
        assert_eq!(r.frame_demand(), FrameDemand::Wait);
        r.background_ready.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(r.host_frame_demand(), FrameDemand::WaitUntil(due), "the open slot acts on the picture again");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_frame_held_on_its_document_pipelines_sleeps_on_their_compile_and_asks_for_work_when_they_finish() {
        let document = layer_core::Document::new(layer_core::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let (signal, woken) = std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
        let packet = crate::test_support::packet(document.scene(), [512; 2]);
        let paused = r.compilation.batch();
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut r, packet, None), layer_render::SubmissionTurn::Held), "a fresh renderer holds its first frame for its pipelines");
        assert!(r.outstanding_terms().contains(&("held frame", Outstanding::Blocked(Input::Compile))), "the held frame sleeps on the compile it waits for: {:?}", r.outstanding_terms());
        drop(paused);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while r.frame_demand() != FrameDemand::Work {
            assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "the compile that held the frame never asked for it again: {:?}", r.outstanding_terms());
        }
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut r, packet, None), layer_render::SubmissionTurn::Ready(_)), "the frame enters once its pipelines compile");
    }
    #[test]
    fn a_reply_whose_producer_leaves_without_sending_has_arrived_as_a_disconnect() {
        let (tx, delivery) = Delivery::<u32>::channel(&Default::default());
        assert!(!delivery.arrived(), "a live producer is still awaited");
        drop(tx);
        assert!(delivery.arrived(), "a producer that leaves ends the wait instead of looking like a later event");
    }
    #[test]
    fn an_abandoned_reply_is_taken_once_as_its_failure_and_a_sent_one_as_its_result() {
        let (tx, delivery) = Delivery::<u32>::channel(&Default::default());
        assert_eq!(delivery.take(), None);
        tx.send(Ok(7)).unwrap();
        drop(tx);
        assert!(delivery.arrived());
        assert_eq!(delivery.take(), Some(Ok(7)), "a result sent before the producer left is delivered first");
        let (tx, delivery) = Delivery::<u32>::channel(&Default::default());
        drop(tx);
        assert!(matches!(delivery.take(), Some(Err(GpuRasterError::WaitFailed(_)))), "the owner receives the abandoned reply as its failure");
    }
    #[test]
    fn a_reply_still_awaited_when_its_device_is_lost_is_taken_once_as_the_loss_and_a_late_result_is_inert() {
        let loss = Arc::new(crate::pipeline_device::DeviceLoss::default());
        let (tx, delivery) = Delivery::<u32>::channel(&loss);
        let (landed, arrived) = Delivery::<u32>::channel(&loss);
        landed.send(Ok(3)).unwrap();
        assert!(arrived.arrived(), "a result that landed before the loss is held");
        assert!(!delivery.arrived(), "a live producer is still awaited");
        loss.report("Canvas GPU stopped (Unknown): test".into());
        let lost = Some(Err(GpuRasterError::WaitFailed("Canvas GPU stopped (Unknown): test".into())));
        assert!(delivery.arrived(), "a lost device ends the wait without its producer");
        tx.send(Ok(7)).unwrap();
        assert_eq!(delivery.take(), lost, "the reply fails with the loss, and the result that lands after it is inert");
        assert_eq!(arrived.take(), Some(Ok(3)), "a result that landed before the loss is still delivered");
        let (tx, abandoned) = Delivery::<u32>::channel(&loss);
        drop(tx);
        assert_eq!(abandoned.take(), lost, "a producer dropped by the loss reports the loss");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn i2_a_decode_a_held_frame_waits_on_wakes_the_host_whichever_was_installed_first() {
        use crate::object_image_mips::{CoordinateSlot, PreparedImageWork};
        for wake_first in [true, false] {
            let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            let (send, woken) = std::sync::mpsc::channel();
            let send = std::sync::Mutex::new(send);
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { let _ = send.lock().unwrap().send(()); });
            if wake_first { r.set_preparation_wake(wake.clone()); }
            let space = r.device.working_space();
            let completion = r.image_decode_queue(space).unwrap().completion();
            if !wake_first { r.set_preparation_wake(wake.clone()); }
            while woken.try_recv().is_ok() {}
            let target = Arc::new(std::sync::Mutex::new(CoordinateSlot::new(&Default::default())));
            completion.land(0, PreparedImageWork::Coordinates { destination: Arc::downgrade(&target), pixels: Ok(Arc::new(vec![7])) });
            assert!(woken.try_recv().is_ok(), "a landed decode wakes the host of the frame held on it (wake first: {wake_first})");
            assert!(r.has_ready_decodes(), "the landed decode is ready for the re-polled frame (wake first: {wake_first})");
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_frame_demand_excludes_held_decode_results_and_drains_them_on_worker() {
        use crate::{object_image_mips::{PreparedImageWork, PreparedMipTile, prepare_image_tile}, scene::sources::SourceUse};
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let source = layer_core::color::source::rgba8_source([64, 64], |_, _| [80, 120, 160, 255]);
        let space = r.device.working_space();
        let pixels = prepare_image_tile(&source, [0; 2], space, &r.device.source_samples, None).unwrap();
        pollster::block_on(r.compilation.prepare_all([&r.scene_pipelines.source.pipeline, &r.scene_pipelines.source.integer])).unwrap();
        r.source_results.push_back((space, PreparedImageWork::Image(PreparedMipTile {
            class: crate::residency::Class::Visible,
            use_: SourceUse::Exact,
            id: layer_core::PortableId::random(),
            source,
            coordinate: [0; 2],
            pixels: Ok(pixels),
        }), r.scene_tiers.ram.charge(0)));
        assert!(r.has_ready_decodes());
        assert_eq!(r.frame_demand(), FrameDemand::Work);
        assert_eq!(r.host_frame_demand(), FrameDemand::Wait);
        assert!(r.drain_ready_decodes().unwrap());
        assert!(!r.has_ready_decodes());
        assert_eq!(r.frame_demand(), FrameDemand::Wait);
        assert_eq!(r.host_frame_demand(), FrameDemand::Wait);
    }
}
