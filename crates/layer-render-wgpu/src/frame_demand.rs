use super::*;
use layer_render::FrameDemand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input { FrameSlot, Decode, Compile, Gpu, Name, Residency, Owner }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demand { Runnable, Blocked(Input), Due(u64), Idle }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp { pub ns: u64, pub instant: web_time::Instant }
impl Stamp {
    pub fn at(ns: u64) -> Self { Self { ns, instant: web_time::Instant::now() } }
    pub fn ns(&self, at: web_time::Instant) -> u64 {
        let nanos = |span: std::time::Duration| span.as_nanos().min(u128::from(u64::MAX)) as u64;
        match at.checked_duration_since(self.instant) {
            Some(later) => self.ns.saturating_add(nanos(later)),
            None => self.ns.saturating_sub(nanos(self.instant.saturating_duration_since(at))),
        }
    }
    pub fn instant(&self, ns: u64) -> web_time::Instant {
        match ns.checked_sub(self.ns) {
            Some(later) => self.instant + std::time::Duration::from_nanos(later),
            None => self.instant.checked_sub(std::time::Duration::from_nanos(self.ns - ns)).unwrap_or(self.instant),
        }
    }
    pub fn after(&self, span: std::time::Duration) -> u64 { self.ns.saturating_add(span.as_nanos().min(u128::from(u64::MAX)) as u64) }
    pub fn frame_demand(&self, demand: Demand) -> FrameDemand {
        match demand { Demand::Runnable => FrameDemand::Work, Demand::Due(at) => FrameDemand::WaitUntil(self.instant(at)), Demand::Blocked(_) | Demand::Idle => FrameDemand::Wait }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadline { pub at: u64, pub need: Option<Input> }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Head { #[default] Absent, Drawable, Held(Input) }
impl Head {
    pub fn of(slot_free: bool, eligible: bool, held: Option<Input>) -> Self {
        match held {
            _ if !slot_free => Self::Held(Input::FrameSlot),
            Some(input) => Self::Held(input),
            None if !eligible => Self::Held(Input::Compile),
            None => Self::Drawable,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeadHold(Option<(u64, Input)>);
impl HeadHold {
    pub fn held(&mut self, notices_before_attempt: u64, blocked: Option<Input>) { self.0 = blocked.map(|input| (notices_before_attempt, input)); }
    pub fn input(&self, notices: u64) -> Option<Input> { self.0.filter(|&(held, _)| held == notices).map(|(_, input)| input) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outlook {
    pub local: bool,
    pub frame: bool,
    pub worker: bool,
    pub blocked: Option<Input>,
    pub slot_blocked: bool,
    pub presentation: Option<Deadline>,
    pub quiet: Option<Deadline>,
}
impl Outlook {
    fn host(&self) -> bool { self.local || self.frame && !self.slot_blocked }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerFacts {
    pub work: bool,
    pub submission: bool,
    pub head: Head,
    pub visible: bool,
    pub presenting: bool,
    pub polls: [Option<u64>; 2],
}

pub const DISPLAY_POLL: std::time::Duration = std::time::Duration::from_millis(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consumer { Host, Worker }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemandState {
    pub consumer: Consumer,
    pub now: u64,
    pub outlook: Outlook,
    pub work: bool,
    pub submission: bool,
    pub head: Head,
    pub deadlines: [Option<Deadline>; 5],
}
impl DemandState {
    pub fn host(now: u64, outlook: Outlook) -> Self {
        let frame = |deadline: Deadline| Deadline { need: deadline.need.or(outlook.slot_blocked.then_some(Input::FrameSlot)), ..deadline };
        Self { consumer: Consumer::Host, now, outlook, work: false, submission: false, head: Head::Drawable,
            deadlines: [outlook.presentation.map(frame), outlook.quiet.map(frame), None, None, None] }
    }
    pub fn worker(now: u64, outlook: Outlook, facts: WorkerFacts) -> Self {
        let frame = match facts.head {
            Head::Drawable => None,
            Head::Absent => Some(Input::Owner),
            Head::Held(input) => Some(input),
        };
        let poll = |at| Deadline { at, need: None };
        Self { consumer: Consumer::Worker, now, outlook, work: facts.work || facts.head == Head::Drawable, submission: facts.submission, head: facts.head,
            deadlines: [
                outlook.presentation.map(|deadline| Deadline { need: deadline.need.or(frame), ..deadline }),
                outlook.quiet,
                (facts.visible && facts.presenting).then(|| poll(now.saturating_add(DISPLAY_POLL.as_nanos() as u64))),
                facts.polls[0].map(poll),
                facts.polls[1].map(poll),
            ] }
    }
}

pub fn classify(state: &DemandState) -> Demand {
    let outlook = &state.outlook;
    let host = outlook.host();
    let deadlines = || state.deadlines.iter().flatten();
    if state.work || outlook.worker || host && (state.submission || state.head == Head::Drawable)
        || state.consumer == Consumer::Worker && deadlines().any(|deadline| deadline.need.is_none() && deadline.at <= state.now) {
        return Demand::Runnable;
    }
    if let Some(at) = deadlines().filter(|deadline| deadline.need.is_none()).map(|deadline| deadline.at).min() {
        return Demand::Due(at);
    }
    let held = match state.head { Head::Held(input) => Some(input), Head::Drawable => Some(outlook.blocked.unwrap_or(Input::Owner)), Head::Absent => None };
    let frame = (outlook.frame && outlook.slot_blocked).then_some(Input::FrameSlot).or(host.then_some(Input::Owner));
    held.or(outlook.blocked).or(frame).or_else(|| deadlines().find_map(|deadline| deadline.need)).map_or(Demand::Idle, Demand::Blocked)
}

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
pub(crate) enum Producer { Compile(Arc<compile::Needs>), RequestCompile(Arc<compile::Needs>), Texture(AssetId), Declaration(u64), Gpu(submission::Submission), Decode(Arc<[crate::object_image_mips::DecodeKey]>), DecodeProgress(u64,Option<crate::object_image_mips::DecodeWait>), Budget(u64) }
impl Producer {
    pub(crate) fn decode(r:&WgpuRasterizer)->Self {
        Self::DecodeProgress(r.preparation_progress(),r.moving_decode.as_ref().map(|(_,queue)|queue.wait_receipt()))
    }
    fn input(&self) -> Input {
        match self { Self::Compile(_) | Self::RequestCompile(_) | Self::Texture(_) => Input::Compile, Self::Declaration(_) => Input::Name, Self::Gpu(_) => Input::Gpu, Self::Decode(_) | Self::DecodeProgress(..) => Input::Decode, Self::Budget(_) => Input::Residency }
    }
    fn pending(&self, r: &WgpuRasterizer, wake: Option<&crate::residency::Wake>) -> bool {
        match self {
            Self::Compile(needs) | Self::RequestCompile(needs) => !needs.ready() && r.compilation.check().is_ok(),
            Self::Texture(id) => r.texture_pending(id),
            Self::Declaration(published) => r.raster_declarations() == *published,
            Self::Gpu(submission) => {
                if let Some(wake) = &r.preparation_wake { r.device.on_next_completion(wake); }
                submission.pending()
            },
            Self::Decode(keys) => keys.iter().any(|key| r.decoding(key)),
            Self::DecodeProgress(progress,receipt) => r.preparation_progress()==*progress
                && receipt.as_ref().is_none_or(|receipt|r.moving_decode.as_ref().is_some_and(|(_,queue)|queue.waits_on(receipt)))
                && r.image_decode_waiting(),
            Self::Budget(seen) => r.factory.memory_budget().wait_ram_reading(*seen, wake),
        }
    }
    fn observe(&self, r: &WgpuRasterizer, wake: Option<&crate::residency::Wake>, allowance: Allowance) -> Turn {
        match self {
            Self::Decode(keys) => r.source_decode_wait(Some(keys), wake).unwrap_or(Turn::Enter(allowance)),
            Self::DecodeProgress(progress, receipt) => {
                let waiting = r.preparation_progress() == *progress
                    && receipt.as_ref().is_none_or(|receipt| r.moving_decode.as_ref().is_some_and(|(_, queue)| queue.waits_on(receipt)));
                if waiting { r.source_decode_wait(None, wake).unwrap_or(Turn::Enter(allowance)) } else { Turn::Enter(allowance) }
            }
            other if other.pending(r, wake) => Turn::Sleep(other.input()),
            _ => Turn::Enter(allowance),
        }
    }
}
impl PartialEq for Producer {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Compile(first), Self::Compile(second)) | (Self::RequestCompile(first), Self::RequestCompile(second)) => Arc::ptr_eq(first, second),
            (Self::Texture(first), Self::Texture(second)) => first == second,
            (Self::Declaration(first), Self::Declaration(second)) => first == second,
            (Self::Gpu(first), Self::Gpu(second)) => first.same(second),
            (Self::Decode(first), Self::Decode(second)) => Arc::ptr_eq(first, second),
            (Self::DecodeProgress(first,queue), Self::DecodeProgress(second,other_queue)) => first==second && queue==other_queue,
            (Self::Budget(first), Self::Budget(second)) => first == second,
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
impl Turn {
    pub(crate) fn parked(need: &crate::residency::Blocked) -> Self {
        match need.gained().then(|| need.room()).flatten() {
            Some(crate::residency::Room::Free) => Self::Enter(Allowance::Spent),
            Some(crate::residency::Room::Evictable) => Self::Enter(Allowance::Fresh),
            None => Self::Dormant,
        }
    }
    pub(crate) fn outstanding(self) -> Option<Outstanding> {
        match self {
            Self::Enter(_) | Self::Deliver => Some(Outstanding::Runnable),
            Self::Sleep(input) => Some(Outstanding::Blocked(input)),
            Self::Dormant => None,
        }
    }
}

impl UnitWait {
    pub(crate) fn refused(need: crate::residency::Blocked, allowance: Allowance) -> Self {
        if need.external() && need.waiting().is_some() {
            return Self::Reclaim(need, Allowance::Fresh);
        }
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
        match self {
            Self::End(error) => Some(error.clone().unwrap_or(GpuRasterError::StrokeMemory)),
            Self::Input(Producer::RequestCompile(needs), _) => needs.error().map(GpuRasterError::Effect),
            _ => None,
        }
    }
    pub(crate) fn observe(&self, r: &WgpuRasterizer) -> Turn { self.observe_with(r, r.preparation_wake.as_ref()) }
    pub(crate) fn observe_with(&self, r: &WgpuRasterizer, wake: Option<&crate::residency::Wake>) -> Turn {
        match self {
            Self::Ready(allowance) => Turn::Enter(*allowance),
            Self::Reclaim(need, _) if need.waiting().is_some_and(|batch| batch.pending_with(wake)) => Turn::Sleep(Input::Residency),
            Self::Reclaim(_, allowance) => Turn::Enter(*allowance),
            Self::Input(Producer::RequestCompile(needs), _) if needs.failed() => Turn::Deliver,
            Self::Input(producer, allowance) => producer.observe(r, wake, *allowance),
            Self::Parked(need) => {
                let releasable = wake.is_none_or(|wake| r.device.on_release(need, wake));
                if releasable { Turn::parked(need) } else { Turn::Dormant }
            },
            Self::End(_) => Turn::Deliver,
        }
    }
    pub(crate) fn demand(&self, r: &WgpuRasterizer) -> Option<Outstanding> {
        self.observe(r).outstanding()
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
        let settling = || self.settling.as_ref().map(|pending| {
            if let Some(demand) = self.stamp_display_turn_demand() { demand }
            else if let Some(input) = self.stamp_merge_wait() { Blocked(input) }
            else if !self.settling_ready() {
                if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
                Blocked(Input::Gpu)
            }
            else if self.retouch.as_ref().is_some_and(|retouch| retouch.heal_pending()) || self.stamp.merge_pending() || pending.capture.as_ref().is_some_and(|capture| !capture.complete()) { Runnable }
            else { Outstanding::either(self.held_frame.as_ref().and_then(|wait| wait.demand(self)), restore).unwrap_or(Runnable) }
        });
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
            emit("transform standby", (!self.moving_pixels.is_empty() && self.transform_preview.is_none())
                .then_some(()).and(self.transform_sources.as_ref()).and_then(|wait| wait.demand(self)))?;
            emit("moving images", self.moving_images_outstanding())?;
            emit("decodes", gated(self.moving_decode.as_ref().is_some_and(|(_, queue)| queue.pending())))?;
            emit("objects", if self.moving_layer.is_none() || self.scale_display.as_ref().is_some_and(|cache| cache.awaits_objects(self)) { scene_objects() } else { None })?;
            emit("display", self.scale_display.as_ref().and_then(|cache| cache.outstanding(self)))?;
            emit("display retention", display_retention())?;
            emit("paper shade", self.paper_work_outstanding())?;
            emit("startup", self.startup_outstanding())?;
            emit("regions", self.regions_outstanding())?;
            emit("selection paint", self.selection_paint_outstanding())?;
            emit("pen-down tiles", gated(self.pen_down_warm_due()))?;
            emit("liquify sources", self.liquify_sources_due().then_some(Runnable))?;
            emit("watercolor", self.wet.demand())?;
            emit("stamp display", self.stamp_display_demand())?;
            emit("raster backing", (!self.raster_ready()).then_some(Blocked(Input::Name)))?;
            emit("stamp backing", self.stamp.backing_pending().then_some(Blocked(Input::Name)))
        })().is_break()
    }
    pub(crate) fn moving_images_outstanding(&self) -> Option<Outstanding> {
        let images = &self.moving_images;
        if images.published() { return Some(Outstanding::Runnable); }
        let buildable = images.buildable(|source, coordinate, format| self.mip_source_resident(source, coordinate, format));
        if !(buildable || self.moving_images_waiting || images.pending()) { return None; }
        if !images.compiled() { return Some(Outstanding::Blocked(Input::Compile)); }
        if !buildable && self.image_decode_waiting() { return Some(Outstanding::Blocked(Input::Decode)); }
        Some(Outstanding::Runnable)
    }
    pub(crate) fn waits_on(&self, input: Input) -> bool {
        match input {
            Input::Decode => self.image_decode_waiting(),
            Input::Compile => self.scene.as_deref().is_some_and(scene::Scene::compiling),
            Input::Name | Input::FrameSlot | Input::Gpu | Input::Residency | Input::Owner => true,
        }
    }
    fn fill_preview_outstanding(&self) -> Option<Outstanding> {
        let fill = self.fill_preview.as_ref()?;
        let key = fill.key();
        if self.fill_preview_drawn() != Some(key) {
            return self.fill_edges_preflight.as_ref().filter(|state| state.pending() && state.serves(fill)).map_or(Some(Outstanding::Runnable), |state| state.demand(self));
        }
        let (_, receipt) = self.fill_preview_shown.as_ref()?;
        Producer::Gpu(receipt.clone()).pending(self, self.preparation_wake.as_ref()).then_some(Outstanding::Blocked(Input::Gpu))
    }
    pub(crate) fn fill_preview_in_flight(&self) -> bool {
        self.fill_preview_shown.as_ref().is_some_and(|(_, receipt)| receipt.pending())
    }
    pub(crate) fn wakes(&self, input: Input) -> bool {
        self.preparation_can_wake() && (input != Input::Gpu || self.gpu_awaited()) && (input != Input::Compile || self.compilation.check().is_ok())
    }
    fn gpu_awaited(&self) -> bool {
        self.gpu_results_pending() || self.papers.awaits_gpu() || self.restore_awaits_gpu() || self.fill_edges_preflight.as_ref().is_some_and(scene::fill_edges::FillEdgesPreflight::awaits_gpu)
    }
    pub(crate) fn frame_slot_blocked(&self) -> bool { !self.can_submit() && self.wakes(Input::FrameSlot) }
    fn term_counts(&self, decodes: bool, term: &'static str) -> bool { decodes || !matches!(term, "held decode results" | "decodes") }
    fn record(&self, outlook: &mut Outlook, term: &'static str, state: Outstanding) {
        match state {
            Outstanding::Runnable if matches!(term, "startup" | "selection paint") => outlook.worker = true,
            Outstanding::Runnable if matches!(term, "settling" | "stamp display") => outlook.local = true,
            Outstanding::Runnable => outlook.frame = true,
            Outstanding::Blocked(input) if !self.wakes(input) => outlook.local = true,
            Outstanding::Blocked(input) => { outlook.blocked.get_or_insert(input); },
        }
    }
    fn terms_outlook(&self, decodes: bool, stamp: Stamp) -> Outlook {
        let slot_blocked = self.frame_slot_blocked();
        let mut outlook = Outlook {
            slot_blocked,
            presentation: self.presentation_due().map(|at| Deadline { at: stamp.ns(at), need: slot_blocked.then_some(Input::FrameSlot) }),
            quiet: self.wet.quiet_due().map(|at| Deadline { at, need: (!self.wet_reports()).then_some(Input::Gpu) }),
            ..Default::default()
        };
        self.visit_outstanding(|term, state| {
            if self.term_counts(decodes, term) { self.record(&mut outlook, term, state); }
            if outlook.host() { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
        });
        outlook
    }
    fn outlook_with(&self, decodes: bool, worker: bool, stamp: Stamp) -> Outlook {
        let extra_worker = worker && (self.region_step_runnable() || self.completion_edge());
        let mut outlook = self.terms_outlook(decodes, stamp);
        let mut worker_ready = worker && (outlook.worker || extra_worker);
        if !worker_ready && !outlook.host() && self.scene_tiers.display.settle() {
            outlook = self.terms_outlook(decodes, stamp);
            worker_ready = worker && (outlook.worker || extra_worker);
        }
        #[cfg(debug_assertions)]
        if !worker_ready && !outlook.host() { self.assert_blocked_inputs_outstanding(); }
        Outlook { worker: worker_ready, ..outlook }
    }
    pub fn outlook(&self, stamp: Stamp) -> Outlook { self.outlook_with(false, true, stamp) }
    pub fn host_demand(outlook: Outlook, stamp: Stamp) -> FrameDemand {
        stamp.frame_demand(classify(&DemandState::host(stamp.ns, Outlook { worker: false, ..outlook })))
    }
    #[cfg(test)]
    fn unwoken(&self) -> Vec<(&'static str, Outstanding)> {
        let slot_blocked = self.frame_slot_blocked();
        let mut terms = Vec::new();
        self.visit_outstanding(|term, state| {
            let mut outlook = Outlook { slot_blocked, ..Default::default() };
            self.record(&mut outlook, term, state);
            if outlook.host() { terms.push((term, state)); }
            std::ops::ControlFlow::Continue(())
        });
        terms
    }
    pub fn stamp(&self) -> Stamp { Stamp::at(self.now_ns()) }
    pub fn completion_edge(&self) -> bool {
        let Some(wake) = self.preparation_wake.as_ref().filter(|_| self.gpu_results_pending()) else { return false; };
        self.device.on_next_completion(wake) != self.observed_completions.load(std::sync::atomic::Ordering::Acquire) && self.frame_results_ready()
    }
    fn frame_results_ready(&self) -> bool {
        self.color_sample_ready() || self.selection_paint_ready() || self.region_results_awaited()
            || self.network_work_readback_ready()
            || self.filter_previews_ready() || self.effect_validation_pending()
            || if self.has_pending_submission() { self.brush_stamp_arrived() } else { self.brush_stamp_ready() }
    }
    fn demand_with(&self, worker: bool) -> FrameDemand {
        let stamp = self.stamp();
        stamp.frame_demand(classify(&DemandState::host(stamp.ns, self.outlook_with(worker, worker, stamp))))
    }
    pub(crate) fn frame_demand(&self) -> FrameDemand {
        if self.object_prefetch_runnable() {
            return FrameDemand::Work;
        }
        self.demand_with(true)
    }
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
        self.region_step_runnable()
            || self.object_prefetch_runnable()
            || self.visit_outstanding(|_, _| std::ops::ControlFlow::Break(()))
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
    #[test]
    fn t1_every_worker_state_runs_an_action_whose_prerequisites_hold_or_parks_on_a_live_producer() {
        let now = 1_000_000_000;
        let ms = 5_000_000;
        let times = [None, Some(now - ms), Some(now), Some(now + ms)];
        let flags = |bits: u32, n: u32| (bits >> n) & 1 == 1;
        let mut cases = 0;
        for queued in 0..=2u8 { for held in [None, Some(Input::Decode)] { for presentation in times { for quiet in times { for bits in 0..1u32 << 13 {
            let [slot_blocked, canvas, brush, dabs, wash, edge, work, submission, local, frame, blocked, visible, presenting] = std::array::from_fn(|n| flags(bits, n as u32));
            cases += 1;
            let blocked = blocked.then_some(Input::Compile);
            let outlook = Outlook { local, frame, worker: edge, blocked, slot_blocked,
                presentation: presentation.map(|at| Deadline { at, need: slot_blocked.then_some(Input::FrameSlot) }),
                quiet: quiet.map(|at| Deadline { at, need: wash.then_some(Input::Gpu) }) };
            let eligible = canvas && (!dabs || brush);
            let head = if queued == 0 { Head::Absent } else { Head::of(!slot_blocked, eligible, held) };
            let state = DemandState::worker(now, outlook, WorkerFacts { work, submission, head, visible, presenting, polls: [None; 2] });
            let demand = classify(&state);
            let context = || format!("queued={queued} held={held:?} presentation={presentation:?} quiet={quiet:?} slot_blocked={slot_blocked} canvas={canvas} brush={brush} dabs={dabs} wash={wash} edge={edge} work={work} submission={submission} local={local} frame={frame} blocked={blocked:?} visible={visible} presenting={presenting} -> {demand:?}");
            assert_eq!(classify(&state), demand, "classification is a pure function of the state: {}", context());
            let host_work = local || frame && !slot_blocked;
            let drawable = head == Head::Drawable;
            let quiet_ready = quiet.is_some_and(|at| at <= now) && !wash;
            let reason = work || edge || drawable || host_work && submission || quiet_ready;
            assert_eq!(demand == Demand::Runnable, reason, "a step runs exactly when an action's prerequisites hold, and no expired deadline it can act on escapes: {}", context());
            let host = classify(&DemandState::host(now, Outlook { worker: false, ..outlook }));
            let owner_acts = matches!(host, Demand::Runnable | Demand::Due(_));
            match (presentation, slot_blocked) {
                (Some(at), false) => assert!(host == Demand::Runnable || matches!(host, Demand::Due(due) if due <= at),
                    "the owner is handed a held picture's deadline, so its frame arrives: {}", context()),
                (Some(_), true) => assert!(host != Demand::Runnable && !matches!(host, Demand::Due(due) if due <= now) || local,
                    "a picture behind a blocked slot hands the owner neither work nor an expired timer: {}", context()),
                (None, _) => {},
            }
            match demand {
                Demand::Runnable => {},
                Demand::Due(at) => {
                    let polls = [(visible && presenting).then(|| now + DISPLAY_POLL.as_nanos() as u64), quiet.filter(|_| !wash)];
                    assert_eq!(Some(at), polls.into_iter().flatten().filter(|at| *at > now).min(), "the earliest deadline the worker can act on wakes it: {}", context());
                },
                Demand::Blocked(input) => {
                    assert!(!(visible && presenting), "a parked worker masks no live poll: {}", context());
                    let live = head == Head::Held(input) || blocked == Some(input) || match input {
                        Input::FrameSlot => slot_blocked && (queued > 0 || frame || presentation.is_some()),
                        Input::Gpu => wash && quiet.is_some(),
                        Input::Owner => owner_acts,
                        Input::Compile | Input::Decode | Input::Name | Input::Residency => false,
                    };
                    assert!(live, "a parked worker names a producer that still owes it a wake: {}", context());
                    if slot_blocked && queued > 0 {
                        assert_eq!(input, Input::FrameSlot, "a frame behind a blocked slot waits for the slot's completion: {}", context());
                    }
                },
                Demand::Idle => assert!(queued == 0 && !frame && !local && !edge && blocked.is_none() && !(visible && presenting) && quiet.is_none() && presentation.is_none(),
                    "only a worker with nothing outstanding is idle: {}", context()),
            }
        }}}}}
        assert_eq!(cases, 3 * 2 * 4 * 4 * (1 << 13));
    }
    #[test]
    fn the_tablet_freeze_state_parks_on_the_frame_slot_and_its_completion_makes_the_held_frame_runnable() {
        let stamp = Stamp::at(4_000_000_000);
        let now = stamp.ns;
        let overdue = now - 3_000_000_000;
        let held = Outlook { frame: true, slot_blocked: true, presentation: Some(Deadline { at: overdue, need: Some(Input::FrameSlot) }), ..Default::default() };
        let facts = |slot_free| WorkerFacts { head: Head::of(slot_free, true, None), ..Default::default() };
        assert_eq!(classify(&DemandState::worker(now, held, facts(false))), Demand::Blocked(Input::FrameSlot));
        assert_eq!(WgpuRasterizer::host_demand(held, stamp), FrameDemand::Wait);
        let released = Outlook { slot_blocked: false, presentation: Some(Deadline { at: overdue, need: None }), ..held };
        assert_eq!(classify(&DemandState::worker(now, released, facts(true))), Demand::Runnable, "the slot's completion lets the held frame submit");
        assert_eq!(WgpuRasterizer::host_demand(released, stamp), FrameDemand::Work, "an open slot asks the host for the frame its work needs");
        let picture = Outlook { frame: false, ..released };
        assert_eq!(WgpuRasterizer::host_demand(picture, stamp), FrameDemand::WaitUntil(stamp.instant(overdue)), "an open slot hands the host the overdue picture's deadline");
    }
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
        let head = Head::of(r.can_submit(), true, None);
        let stamp = Stamp::at(1_000_000_000);
        assert_eq!(classify(&DemandState::worker(stamp.ns, r.outlook(stamp), WorkerFacts { head, ..Default::default() })), Demand::Blocked(Input::FrameSlot),
            "a worker holding a frame behind the blocked slot parks on the slot's completion");
        r.background_ready.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(r.host_frame_demand(), FrameDemand::WaitUntil(due), "the open slot acts on the picture again");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clk1_the_renderer_deadlines_reach_the_worker_on_its_runtime_clock_from_one_stamp_and_the_owner_at_the_same_instant() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.set_preparation_wake(Arc::new(|| {}));
        r.composite_revision = r.composite_revision.wrapping_add(1);
        r.presentation_released = Some(web_time::Instant::now());
        let due = r.presentation_due().expect("a held picture names its settle deadline");
        for runtime in [7, 3_600_000_000_000] {
            let stamp = Stamp::at(runtime);
            let settle = r.outlook(stamp).presentation.expect("the outlook carries the settle deadline").at;
            assert_eq!(settle, stamp.ns + (due - stamp.instant).as_nanos() as u64, "the deadline lands on the runtime clock, offset from the stamp's own instant");
            assert_eq!(classify(&DemandState::worker(stamp.ns, r.outlook(stamp), WorkerFacts { visible: false, ..Default::default() })), Demand::Blocked(Input::Owner));
            assert_eq!(WgpuRasterizer::host_demand(r.outlook(stamp), stamp), FrameDemand::WaitUntil(due), "the owner's timer is the renderer's own instant");
            let polled = classify(&DemandState::worker(stamp.ns, r.outlook(stamp), WorkerFacts { visible: true, presenting: true, ..Default::default() }));
            assert_eq!(polled, Demand::Due(stamp.after(DISPLAY_POLL)), "a worker poll is timed on the same runtime clock");
        }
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
    #[cfg(not(target_arch = "wasm32"))]
    fn counted_preparation(r: &mut WgpuRasterizer) -> (Arc<std::sync::atomic::AtomicU64>, std::sync::mpsc::Receiver<()>) {
        let notices = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (signal, woken) = std::sync::mpsc::channel();
        let counted = notices.clone();
        r.set_preparation_wake(Arc::new(move || { counted.fetch_add(1, std::sync::atomic::Ordering::AcqRel); let _ = signal.send(()); }));
        (notices, woken)
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_head_the_renderer_held_on_a_compile_parks_the_worker_until_the_compile_notifies_it() {
        let document = layer_core::Document::new(layer_core::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let (notices, woken) = counted_preparation(&mut r);
        let packet = crate::test_support::packet(document.scene(), [512; 2]);
        let paused = r.compilation.batch();
        let stamp = r.stamp();
        let worker = |r: &WgpuRasterizer, hold: &HeadHold| classify(&DemandState::worker(stamp.ns, r.outlook(stamp),
            WorkerFacts { head: Head::of(r.can_submit(), true, hold.input(notices.load(std::sync::atomic::Ordering::Acquire))), ..Default::default() }));
        let mut hold = HeadHold::default();
        assert_eq!(worker(&r, &hold), Demand::Runnable, "an unattempted drawable head is the worker's work");
        let attempt = notices.load(std::sync::atomic::Ordering::Acquire);
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut r, packet, None), layer_render::SubmissionTurn::Held));
        hold.held(attempt, r.outlook(stamp).blocked);
        for poll in 0..3 {
            assert_eq!(worker(&r, &hold), Demand::Blocked(Input::Compile), "poll {poll}: a head the renderer held parks on its compile instead of retrying");
        }
        drop(paused);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            match worker(&r, &hold) {
                Demand::Runnable => {
                    let attempt = notices.load(std::sync::atomic::Ordering::Acquire);
                    match layer_render::CanvasRenderer::submission_turn(&mut r, packet, None) {
                        layer_render::SubmissionTurn::Ready(_) => break,
                        layer_render::SubmissionTurn::Held => hold.held(attempt, r.outlook(stamp).blocked),
                        _ => panic!("the head neither entered nor stayed held"),
                    }
                }
                Demand::Blocked(Input::Compile) => assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(),
                    "the compile never notified the parked worker"),
                demand => panic!("a held head classified as {demand:?}"),
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_compile_that_notifies_after_the_worker_observes_its_block_and_before_the_hold_is_recorded_releases_the_head() {
        let document = layer_core::Document::new(layer_core::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let (notices, woken) = counted_preparation(&mut r);
        let packet = crate::test_support::packet(document.scene(), [512; 2]);
        let paused = r.compilation.batch();
        let stamp = r.stamp();
        let attempt = notices.load(std::sync::atomic::Ordering::Acquire);
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut r, packet, None), layer_render::SubmissionTurn::Held));
        let blocked = r.outlook(stamp).blocked;
        assert_eq!(blocked, Some(Input::Compile), "the worker observes the head blocked on its compile");
        drop(paused);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while r.outlook(stamp).blocked == Some(Input::Compile) {
            assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(), "the compile never notified");
        }
        assert!(notices.load(std::sync::atomic::Ordering::Acquire) > attempt, "the last pipeline's compile has notified");
        let mut hold = HeadHold::default();
        hold.held(attempt, blocked);
        let head = Head::of(r.can_submit(), true, hold.input(notices.load(std::sync::atomic::Ordering::Acquire)));
        assert_eq!(head, Head::Drawable, "the hold counts notices from before the observation, so the compile's notice releases it");
        assert_eq!(classify(&DemandState::worker(stamp.ns, r.outlook(stamp), WorkerFacts { head, ..Default::default() })), Demand::Runnable);
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut r, packet, None), layer_render::SubmissionTurn::Ready(_)), "the released head enters");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn astra8_an_adopted_color_candidate_wakes_its_worker_when_a_pipeline_unique_to_it_compiles() {
        let mut current = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (signal, woken) = std::sync::mpsc::channel();
        current.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
        let color = layer_core::color::DocumentColor { depth: layer_core::color::SampleDepth::F16, ..Default::default() };
        let mut document = layer_core::Document::new(layer_core::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let root = document.artwork.root;
        document.artwork.compositions.get_mut(root).unwrap().color = color;
        let mut adopted = current.color_candidate_staged(color).unwrap();
        drop(current);
        adopted.finish_startup_catalog();
        let packet = crate::test_support::packet(document.scene(), [512; 2]);
        let paused = adopted.compilation.batch();
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut adopted, packet, None), layer_render::SubmissionTurn::Held), "the adopted renderer holds a frame for its own cold pipelines");
        assert!(adopted.outstanding_terms().contains(&("held frame", Outstanding::Blocked(Input::Compile))), "the held frame sleeps on the compile: {:?}", adopted.outstanding_terms());
        while woken.try_recv().is_ok() {}
        drop(paused);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while adopted.frame_demand() != FrameDemand::Work {
            assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(),
                "the adopted renderer's compile never woke the worker: {:?}", adopted.outstanding_terms());
        }
        assert!(matches!(layer_render::CanvasRenderer::submission_turn(&mut adopted, packet, None), layer_render::SubmissionTurn::Ready(_)), "the frame enters once its pipelines compile");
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
    #[test]
    fn external_refused_wait_always_restarts_with_fresh_allowance_while_local_stays_bounded() {
        let tier = Arc::new(crate::residency::Tier::default());
        let first = crate::residency::Search::open([]);
        let first_need = tier.wanting(crate::residency::Class::Authored, 64).awaiting(first.batch());
        assert!(matches!(UnitWait::refused(first_need, Allowance::Spent), UnitWait::Reclaim(_, Allowance::Fresh)));
        let settled = crate::residency::Search::open([]).seal();
        let settled_need = tier.wanting(crate::residency::Class::Authored, 64).awaiting(settled);
        assert!(matches!(UnitWait::refused(settled_need.clone(), Allowance::Fresh), UnitWait::Reclaim(_, Allowance::Fresh)));
        assert_eq!(UnitWait::refused(settled_need.reclaiming(None), Allowance::Fresh), UnitWait::End(None));
        let local = crate::residency::Search::open([]);
        let local_need = tier.wanting(crate::residency::Class::Visible, 64).reclaiming(Some(local.batch()));
        assert!(matches!(UnitWait::refused(local_need.clone(), Allowance::Fresh), UnitWait::Reclaim(_, Allowance::Spent)));
        assert_eq!(UnitWait::refused(local_need, Allowance::Spent), UnitWait::End(None));
        drop((first, local));
    }
}
