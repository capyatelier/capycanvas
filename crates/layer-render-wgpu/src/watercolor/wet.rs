use super::{Dab, Look, Phase, Timeline, WetLayer, SAMPLES, TILE_PIXELS};
use crate::{frame_demand::{Input, Outstanding}, submission::CommandEncoder, GpuRasterError, PipelineDevice};
use layer_core::{paper::PaperBinding, raster::{RasterIdentity, RasterRevision}, BrushExecution, Selection, SourceTarget, StrokeId};
use layer_render::{DabBatch, DabBatchKind, DabMode, DabStyle, FramePacket, WetStatus};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc, OnceLock, Weak};

const SETTLE: f32 = 0.05;
const SETTLED_PAPER: u64 = 180;
const FORCED_PAPER: u64 = 20 * 360;
const LOOKAHEAD_NS: u64 = 4_000_000;
const QUIET_REPEAT: std::time::Duration = std::time::Duration::from_secs(2);
const BORDERS: [[i64; 2]; 8] = [[1, 0], [0, 1], [-1, 0], [0, -1], [1, 1], [-1, 1], [-1, -1], [1, -1]];
pub(crate) const EPSILON: f32 = 1. / 512.;
pub(crate) const STALEST: u64 = 8;
const FIRST_BUDGET: usize = 12;
const FEWEST_WRITES: usize = 2;
const MOST_WRITES: usize = 36;
const LOAD_FRAMES: usize = 30;
const RATE_FRAMES: u32 = 8;
const TIMED_FRAMES: usize = 8;
const STEP_SAMPLE_INTERVAL: u64 = 8;
pub(crate) const PAGE_BYTES: u64 = (TILE_PIXELS * TILE_PIXELS * 16) as u64;

pub(crate) fn simulates(style: &DabStyle) -> bool { style.execution == BrushExecution::Watercolor && style.mode == DabMode::Paint }

pub(crate) fn simulated(batch: &DabBatch) -> bool {
    simulates(&batch.style) && matches!(batch.target, SourceTarget::Paint(_)) && !matches!(batch.kind, DabBatchKind::RasterOperation(_))
}

pub(crate) fn painting<'a>(packet: FramePacket<'a>) -> impl Iterator<Item = &'a DabBatch> {
    packet.dab_batches.iter().filter(|batch| batch.kind == DabBatchKind::Persistent && simulated(batch))
}

fn transport(style: &DabStyle) -> [f32; 4] {
    style.transport.as_ref().map_or([0.52, 0.16, 13., 0.86], |t| [t.wet_flow, t.dry_flow, t.distance, t.water_load])
}

impl Dab {
    pub(crate) fn of(dab: &layer_render::Dab, style: &DabStyle) -> Self {
        let [r, g, b, alpha] = dab.color_rgba_linear;
        let load = alpha * style.opacity * style.wet_mix.amount_of_paint * (1. - style.wet_mix.dilution);
        Self {
            center: [dab.center.x, dab.center.y],
            radii: dab.radii,
            rotation: dab.rotation,
            hardness: dab.hardness,
            water: 0.55 + 1.15 * transport(style)[3],
            absorbance: [r, g, b].map(|c| -c.clamp((-5f32).exp(), 1.).ln() * load),
            pickup: 1. - (1. - style.wet_mix.pull).powf(style.spacing.min(1.)),
            flow: dab.flow,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Context { pub paper: Option<PaperBinding>, pub selection: Option<Arc<Selection>>, pub alpha_locked: bool }
impl Context {
    pub(crate) fn of(style: &DabStyle) -> Self {
        Self { paper: style.paper.clone(), selection: style.selection.clone(), alpha_locked: style.alpha_locked }
    }
}

pub(crate) fn tile_grid(extent: [u32; 2]) -> [u32; 2] { extent.map(|n| n.div_ceil(TILE_PIXELS)) }

pub(crate) use layer_render::watercolor_footprint as footprint;

const BAKE_MARGIN: f32 = 20.;

pub(crate) fn tile_hits_circle(tile: [u32; 2], center: [f32; 2], radius: f32, expand: f32) -> bool {
    let side = TILE_PIXELS as f32;
    let [x0, y0] = [tile[0] as f32 * side - expand, tile[1] as f32 * side - expand];
    let [x1, y1] = [(tile[0] + 1) as f32 * side + expand, (tile[1] + 1) as f32 * side + expand];
    let dx = (x0 - center[0]).max(0.).max(center[0] - x1);
    let dy = (y0 - center[1]).max(0.).max(center[1] - y1);
    dx * dx + dy * dy <= radius * radius
}

pub(crate) fn bake_footprint(dabs: &[layer_render::Dab], tiles: [u32; 2]) -> impl Iterator<Item = [u32; 2]> + '_ {
    let side = TILE_PIXELS as f32;
    dabs.iter().filter(|dab| dab.flow > 0.).flat_map(move |dab| {
        let radius = dab.radii[0].max(dab.radii[1]) * 1.07 + 4.;
        let reach = radius + BAKE_MARGIN;
        let span = |center: f32, tiles: u32| {
            let [first, last] = [center - reach, center + reach].map(|v| (v / side).floor());
            first.max(0.) as u32..(last + 1.).clamp(0., tiles as f32) as u32
        };
        let [columns, rows] = [span(dab.center.x, tiles[0]), span(dab.center.y, tiles[1])];
        let center = [dab.center.x, dab.center.y];
        rows.flat_map(move |y| columns.clone().filter(move |&x| tile_hits_circle([x, y], center, radius, BAKE_MARGIN)).map(move |x| [x, y]))
    })
}

pub(crate) enum Op { Drop(SourceTarget), Disown(SourceTarget), Close(SourceTarget), Backstop(SourceTarget), Settle(Box<crate::scene::Settlement>), Inject(Vec<(usize, usize)>) }

#[derive(Default)]
pub(crate) struct Writes { pub tiles: BTreeSet<[u32; 2]>, pub capture: Option<RasterRevision>, pub reset: bool, pub growth: Vec<[u32; 2]> }

#[derive(Default)]
pub(crate) struct Plan {
    pub ready: bool,
    pub settling: bool,
    pub failure: Option<GpuRasterError>,
    pub ops: VecDeque<(usize, Op)>,
    pub writes: BTreeMap<SourceTarget, Writes>,
    pub outputs: Vec<(SourceTarget, [u32; 2])>,
    pub required: Vec<(SourceTarget, [u32; 2])>,
    pub bytes: u64,
    pub growth: u64,
}

#[derive(Clone)]
struct Sample { ticket: u64, paper: u64, epoch: u64, steps: u64, taken: u64, slots: Arc<[(u32, [u32; 2], u32)]>, words: Option<Option<Arc<[u32]>>> }

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct Written { pub projection: u64, since: u64, drift: f32, peak: Option<f32>, frame: u64, due: Option<u64> }

#[derive(Clone)]
pub(crate) struct WetTarget {
    pub layer: WetLayer,
    pub look: Look,
    pub context: Context,
    pub bases: BTreeMap<[u32; 2], Option<wgpu::TextureView>>,
    pub frozen: bool,
    pub ending: Option<RasterIdentity>,
    pub ended: bool,
    pub stroke: StrokeId,
    pub projection: u64,
    pub written: BTreeMap<[u32; 2], Written>,
    pub fresh: BTreeSet<[u32; 2]>,
    pub captured: Option<RasterIdentity>,
    pub freeze: u64,
    pub inked: u64,
    pub selection: Option<Arc<crate::selection_clip::SelectionClip>>,
    pub charge: Arc<crate::residency::Charge>,
    pub session: u64,
    pub binary: bool,
    requests: BTreeSet<[u32; 2]>,
    epoch: u64,
    dry_since: Option<u64>,
    samples: VecDeque<Sample>,
    stepped: u64,
    observed: u64,
}

impl WetTarget {
    pub(crate) fn tiles(&self) -> [u32; 2] { tile_grid(self.layer.extent()) }
    fn neighbour(&self, tile: [u32; 2], [dx, dy]: [i64; 2]) -> Option<[u32; 2]> {
        let at = [i64::from(tile[0]) + dx, i64::from(tile[1]) + dy];
        let inside = |v: i64, n: u32| u32::try_from(v).ok().filter(|v| *v < n);
        let grid = self.tiles();
        Some([inside(at[0], grid[0])?, inside(at[1], grid[1])?])
    }
    pub(crate) fn requested(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.requests.iter().copied().filter(|_| !self.frozen && !self.ended) }
    fn allocate(&mut self, encoder: &mut CommandEncoder, tiles: impl IntoIterator<Item = [u32; 2]>) -> Result<bool, GpuRasterError> {
        let mut allocated = false;
        for tile in tiles {
            if self.layer.slot(tile).is_some() { continue; }
            self.layer.allocate(encoder, tile).ok_or(GpuRasterError::StrokeMemory)?;
            self.epoch += 1;
            allocated = true;
        }
        Ok(allocated)
    }
    pub(crate) fn unread(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.layer.tiles().filter(|tile| !self.bases.contains_key(tile)) }
    pub(crate) fn stale(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.layer.tiles().filter(|tile| !self.current(*tile)) }
    pub(crate) fn current(&self, tile: [u32; 2]) -> bool { self.written.get(&tile).is_some_and(|written| written.projection == self.projection) }
    pub(crate) fn due(&self, tile: [u32; 2], ahead: u64, frame: u64) -> Option<f32> {
        let written = self.written.get(&tile).copied().unwrap_or_default();
        if self.binary { return (ahead > 0 || written.projection != self.projection).then_some(f32::INFINITY); }
        let steps = self.stepped + ahead;
        if steps <= written.since { return None; }
        let Some(peak) = written.peak else { return Some(f32::INFINITY) };
        let lag = written.drift + steps.saturating_sub(written.since.max(self.observed)) as f32 * peak;
        (lag >= EPSILON || written.due.is_some() || written.drift > 0. && frame.saturating_sub(written.frame) >= STALEST).then_some(lag)
    }
    pub(crate) fn overdue(&self, tile: [u32; 2], frame: u64) -> Option<u64> {
        self.written.get(&tile)?.due.filter(|due| frame.saturating_sub(*due) >= STALEST)
    }
    fn lagging(&self) -> bool { self.layer.tiles().any(|tile| self.due(tile, 0, u64::MAX).is_some()) }
    pub(crate) fn bytes(&self) -> u64 { self.layer.bytes() + self.bases.values().flatten().count() as u64 * PAGE_BYTES }
}

#[derive(Clone)]
struct Step {
    phase: Phase,
    projection: u64,
    written: BTreeMap<[u32; 2], Written>,
    fresh: BTreeSet<[u32; 2]>,
    captured: Option<RasterIdentity>,
    ended: bool,
    frozen: (bool, u64),
    samples: usize,
    stepped: u64,
}
impl Step {
    fn of(wet: &WetTarget) -> Self {
        Self { phase: wet.layer.phase(), projection: wet.projection, written: wet.written.clone(), fresh: wet.fresh.clone(), captured: wet.captured,
            ended: wet.ended, frozen: (wet.frozen, wet.freeze), samples: wet.samples.len(), stepped: wet.stepped }
    }
    fn undo(self, wet: &mut WetTarget) {
        wet.layer.set_phase(self.phase);
        (wet.projection, wet.written, wet.fresh, wet.captured, wet.ended, wet.stepped) = (self.projection, self.written, self.fresh, self.captured, self.ended, self.stepped);
        (wet.frozen, wet.freeze) = self.frozen;
        wet.samples.truncate(self.samples);
    }
}

enum Prior { Absent, Whole(Box<WetTarget>), Stepped(Box<Step>) }

struct Activity { target: SourceTarget, session: u64, ticket: u64, words: Option<Arc<[u32]>> }

#[derive(Clone)]
struct Capture { target: SourceTarget, revision: RasterRevision, session: u64, projection: u64 }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Watermark { pub stroke: StrokeId, pub accepted: u64, pub closed: bool }
impl Watermark {
    fn start(stroke: StrokeId) -> Self { Self { stroke, accepted: 0, closed: false } }
    pub(crate) fn admit(mark: Option<Self>, batch: &DabBatch) -> Result<(usize, Self), GpuRasterError> {
        let count = u64::from(batch.dab_count);
        let through = batch.first_stroke_dab + count;
        let mark = match mark {
            Some(mark) if mark.stroke > batch.stroke_id => return Ok((count as usize, mark)),
            Some(mark) if mark.stroke == batch.stroke_id => mark,
            _ => Self::start(batch.stroke_id),
        };
        if batch.first_stroke_dab > mark.accepted { return Err(GpuRasterError::Invariant("a watercolor batch skips dabs its wash never received")); }
        if mark.closed && through > mark.accepted { return Err(GpuRasterError::Invariant("a watercolor batch extends a stroke after its wash ended")); }
        let skip = mark.accepted.saturating_sub(batch.first_stroke_dab).min(count) as usize;
        Ok((skip, Self { accepted: mark.accepted.max(through), closed: mark.closed || batch.stroke_end, ..mark }))
    }
}

#[derive(Clone, Default)]
pub(crate) struct WetState {
    pub timeline: Timeline,
    pub targets: BTreeMap<SourceTarget, WetTarget>,
    projection: u64,
    sessions: u64,
    freezes: u64,
    captures: Vec<Capture>,
    ordinals: BTreeMap<SourceTarget, Watermark>,
}

struct Snapshot {
    timeline: Timeline,
    projection: u64,
    sessions: u64,
    freezes: u64,
    captures: Option<Vec<Capture>>,
    targets: BTreeMap<SourceTarget, Prior>,
    ordinals: BTreeMap<SourceTarget, Option<Watermark>>,
    reports: [usize; 2],
}

struct LeaseState { targets: BTreeSet<SourceTarget>, cancelled: AtomicBool }

pub(crate) struct Lease(Arc<LeaseState>);
impl Lease {
    pub(crate) fn cancelled(&self) -> bool { self.0.cancelled.load(Ordering::Acquire) }
}

pub(crate) enum Timing { Awaiting(u64), Elapsed(Option<u64>), Absent, Completion(Arc<OnceLock<web_time::Instant>>) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gpu { Elapsed(u64), Missing, Paced(bool) }

struct Observed { cpu_ns: u64, submitted: web_time::Instant, timing: Timing, display_hz: u32 }

fn over(ns: u64, period_ns: u64) -> bool { ns * 5 > period_ns * 4 }
fn period_ns(display_hz: u32) -> u64 { 1_000_000_000 / u64::from(display_hz.max(1)) }

pub(crate) struct Wet {
    state: WetState,
    staged: Option<Snapshot>,
    origin: web_time::Instant,
    tickets: u64,
    flat_paper: Option<wgpu::TextureView>,
    sender: mpsc::Sender<Activity>,
    receiver: mpsc::Receiver<Activity>,
    dropped: Vec<(SourceTarget, StrokeId)>,
    unowned: Vec<SourceTarget>,
    quiet: BTreeMap<SourceTarget, (u64, web_time::Instant)>,
    leases: std::sync::Mutex<Vec<Weak<LeaseState>>>,
    writes: u64,
    frames: u64,
    budget: usize,
    display_hz: u32,
    strain: u8,
    headroom: bool,
    step_samples: u64,
    timer: Option<StepTimer>,
    costs: VecDeque<u64>,
    strained: u32,
    spare: u32,
    observed: VecDeque<Observed>,
    changes: Vec<Option<f32>>,
}

struct StepTimer { timer: crate::frame_timing::GpuFrameTimer, steps: BTreeMap<u64, u64>, next: u64, begun: bool }

impl Default for Wet {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self { state: WetState::default(), staged: None, origin: web_time::Instant::now(), tickets: 0, flat_paper: None,
            sender, receiver, dropped: Vec::new(), unowned: Vec::new(), quiet: BTreeMap::new(), leases: Default::default(), writes: 0, frames: 0,
            budget: FIRST_BUDGET, display_hz: 60, strain: 0, headroom: false, step_samples: 0, timer: None, costs: VecDeque::new(), strained: 0,
            spare: 0, observed: VecDeque::new(), changes: Vec::new() }
    }
}

impl Wet {
    pub(crate) fn targets(&self) -> &BTreeMap<SourceTarget, WetTarget> { &self.state.targets }
    pub(crate) fn target(&self, target: SourceTarget) -> Option<&WetTarget> { self.state.targets.get(&target) }
    pub(crate) fn target_mut(&mut self, target: SourceTarget) -> Option<&mut WetTarget> {
        self.touch(target);
        self.state.targets.get_mut(&target)
    }
    pub(crate) fn owns(&self, target: SourceTarget, tile: [u32; 2]) -> bool { self.target(target).is_some_and(|wet| wet.layer.slot(tile).is_some()) }
    pub(crate) fn watermark(&self, target: SourceTarget) -> Option<Watermark> { self.state.ordinals.get(&target).copied() }
    pub(crate) fn flowing(&self) -> bool { self.state.targets.values().any(|wet| !wet.ended && (!wet.frozen || !wet.samples.is_empty())) }
    pub(crate) fn writing(&self) -> bool {
        self.flowing() || self.state.targets.iter().any(|(&target, wet)| !wet.ended && !self.leased(target) && wet.lagging())
    }
    pub(crate) fn demand(&self) -> Option<Outstanding> {
        if self.writing() { return Some(Outstanding::Runnable); }
        (!self.state.captures.is_empty()).then_some(Outstanding::Blocked(Input::Name))
    }
    fn still(&self) -> impl Iterator<Item = (SourceTarget, u64)> + '_ {
        self.state.targets.iter().filter(|(_, wet)| wet.frozen && !wet.ended).map(|(&target, wet)| (target, wet.freeze)).filter(|(target, _)| !self.capturing(*target))
    }
    pub(crate) fn quiet_due(&self) -> Option<web_time::Instant> {
        self.still().filter_map(|(target, freeze)| self.quiet.get(&target).filter(|(quiet, _)| *quiet == freeze).map(|(_, at)| *at + QUIET_REPEAT)).min()
    }
    fn capturing(&self, target: SourceTarget) -> bool { self.state.captures.iter().any(|capture| capture.target == target) }
    pub(crate) fn marked(&self) -> impl Iterator<Item = SourceTarget> + '_ { self.state.ordinals.keys().copied() }

    pub(crate) fn flat_paper(&mut self, device: &PipelineDevice, queue: &wgpu::Queue) -> wgpu::TextureView {
        self.flat_paper.get_or_insert_with(|| {
            use wgpu::util::DeviceExt;
            device.create_texture_with_data(queue, &wgpu::TextureDescriptor {
                label: Some("Watercolor flat paper"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }, wgpu::util::TextureDataOrder::LayerMajor, &[128]).create_view(&Default::default())
        }).clone()
    }

    pub(crate) fn begin(&mut self) {
        if self.staged.is_some() { return; }
        let state = &self.state;
        self.staged = Some(Snapshot { timeline: state.timeline, projection: state.projection, sessions: state.sessions, freezes: state.freezes, captures: None,
            targets: BTreeMap::new(), ordinals: BTreeMap::new(), reports: [self.dropped.len(), self.unowned.len()] });
    }
    fn touch(&mut self, target: SourceTarget) {
        let Some(staged) = &mut self.staged else { return };
        let current = self.state.targets.get(&target);
        if let (Some(Prior::Stepped(step)), Some(wet)) = (staged.targets.get(&target), current) {
            let mut whole = wet.clone();
            step.clone().undo(&mut whole);
            staged.targets.insert(target, Prior::Whole(Box::new(whole)));
        }
        staged.targets.entry(target).or_insert_with(|| current.map_or(Prior::Absent, |wet| Prior::Whole(Box::new(wet.clone()))));
    }
    fn touch_step(&mut self, target: SourceTarget) {
        let (Some(staged), Some(wet)) = (&mut self.staged, self.state.targets.get(&target)) else { return };
        staged.targets.entry(target).or_insert_with(|| Prior::Stepped(Box::new(Step::of(wet))));
    }
    pub(crate) fn stepping_mut(&mut self, target: SourceTarget) -> Option<&mut WetTarget> {
        self.touch_step(target);
        self.state.targets.get_mut(&target)
    }
    fn note_captures(&mut self) {
        if let Some(staged) = &mut self.staged { staged.captures.get_or_insert_with(|| self.state.captures.clone()); }
    }
    fn mark(&mut self, target: SourceTarget, mark: Option<Watermark>) {
        if let Some(staged) = &mut self.staged { staged.ordinals.entry(target).or_insert_with(|| self.state.ordinals.get(&target).copied()); }
        match mark {
            Some(mark) => { self.state.ordinals.insert(target, mark); }
            None => { self.state.ordinals.remove(&target); }
        }
    }
    pub(crate) fn accept(&mut self, tier: &Arc<crate::residency::Tier>, queue: &wgpu::Queue) {
        self.frames += 1;
        if let Some(timer) = self.timer.as_mut().filter(|timer| timer.begun) {
            timer.begun = false;
            timer.timer.submitted(queue);
        }
        if self.staged.take().is_none() { return; }
        for wet in self.state.targets.values_mut() {
            if wet.charge.bytes() != wet.bytes() { wet.charge = Arc::new(tier.charge(wet.bytes())); }
        }
    }
    pub(crate) fn abandon(&mut self) {
        if let Some(timer) = &mut self.timer { timer.begun = false; }
        let Some(snapshot) = self.staged.take() else { return };
        self.state.timeline = snapshot.timeline;
        self.state.projection = snapshot.projection;
        self.state.sessions = snapshot.sessions;
        self.state.freezes = snapshot.freezes;
        if let Some(captures) = snapshot.captures { self.state.captures = captures; }
        for (target, prior) in snapshot.targets {
            match prior {
                Prior::Absent => { self.state.targets.remove(&target); }
                Prior::Whole(wet) => { self.state.targets.insert(target, *wet); }
                Prior::Stepped(step) => if let Some(wet) = self.state.targets.get_mut(&target) { step.undo(wet); },
            }
        }
        for (target, ordinal) in snapshot.ordinals {
            match ordinal { Some(ordinal) => { self.state.ordinals.insert(target, ordinal); } None => { self.state.ordinals.remove(&target); } }
        }
        self.dropped.truncate(snapshot.reports[0]);
        self.unowned.truncate(snapshot.reports[1]);
    }

    fn changed(&mut self, target: SourceTarget) {
        self.state.projection += 1;
        let projection = self.state.projection;
        if let Some(wet) = self.stepping_mut(target) { wet.projection = projection; }
    }
    pub(crate) fn writes(&self) -> u64 { self.writes }
    pub(crate) fn frames(&self) -> u64 { self.frames }
    pub(crate) fn budget(&self) -> usize { self.budget }
    #[cfg(test)]
    pub(crate) fn display_rate(&self) -> u32 { self.display_hz }
    #[cfg(test)]
    pub(crate) fn strain(&self) -> u8 { self.strain }
    pub(crate) fn set_display_rate(&mut self, hertz: u32) {
        self.display_hz = if hertz == 0 { 60 } else { hertz };
        self.headroom = false;
        (self.strained, self.spare) = (0, 0);
    }
    pub(crate) fn stepped(&mut self, step_ns: u64) {
        if self.costs.len() == LOAD_FRAMES { self.costs.pop_front(); }
        self.costs.push_back(step_ns);
    }
    #[cfg(test)]
    pub(crate) fn step_costs(&self) -> usize { self.costs.len() }
    #[cfg(test)]
    pub(crate) fn newest_cpu_ns(&self) -> Option<u64> { self.observed.back().map(|observed| observed.cpu_ns) }
    pub(crate) fn submitted_frame(&mut self, begun: web_time::Instant, timing: Timing) {
        let submitted = web_time::Instant::now();
        self.observed.push_back(Observed { cpu_ns: submitted.saturating_duration_since(begun).as_nanos() as u64, submitted, timing, display_hz: self.display_hz });
    }
    pub(crate) fn observe(&mut self, samples: Vec<(u64, Option<u64>)>, now: web_time::Instant) {
        for (frame, elapsed) in samples {
            let awaiting = self.observed.iter_mut().find(|observed| matches!(observed.timing, Timing::Awaiting(awaited) if awaited == frame));
            if let Some(observed) = awaiting { observed.timing = Timing::Elapsed(elapsed); }
        }
        while let Some(front) = self.observed.front() {
            let (overdue, period_ns) = (self.observed.len() > TIMED_FRAMES, period_ns(front.display_hz));
            let lag = |done: web_time::Instant| done.saturating_duration_since(front.submitted).as_nanos() as u64;
            let gpu = match &front.timing {
                Timing::Elapsed(Some(ns)) => Gpu::Elapsed(*ns),
                Timing::Elapsed(None) | Timing::Absent => Gpu::Missing,
                Timing::Awaiting(_) => break,
                Timing::Completion(done) => match done.get() {
                    Some(&done) => Gpu::Paced(!over(lag(done), period_ns)),
                    None if overdue || over(lag(now), period_ns) => Gpu::Paced(false),
                    None => break,
                },
            };
            let Observed { cpu_ns, display_hz, .. } = self.observed.pop_front().unwrap();
            self.judge(cpu_ns, gpu, display_hz);
        }
    }
    fn max_steps(&self) -> u64 {
        let step_ns = self.costs.iter().sum::<u64>().checked_div(self.costs.len() as u64).unwrap_or(0);
        let period = period_ns(self.display_hz);
        if self.strain > 0 || self.strained > 0 || !self.headroom || step_ns * 2 > period / 2 {
            1
        } else {
            super::timeline::MAX_STEPS_PER_FRAME
        }
    }
    #[cfg(test)]
    pub(crate) fn due_for(&mut self, present_ns: u64) -> u64 {
        let limit = self.max_steps();
        self.state.timeline.due_paced(present_ns, self.strain, limit)
    }
    #[cfg(test)]
    pub(crate) fn timed(&mut self, cpu_ns: u64, gpu: Gpu) { self.judge(cpu_ns, gpu, self.display_hz) }
    fn judge(&mut self, cpu_ns: u64, gpu: Gpu, mode_hz: u32) {
        let period_ns = period_ns(mode_hz);
        let within = |ns: u64| ns * 10 < period_ns * 7;
        let late = over(cpu_ns, period_ns) || matches!(gpu, Gpu::Elapsed(ns) if over(ns, period_ns));
        if late { self.budget = self.budget.div_ceil(2).max(FEWEST_WRITES); }
        else if matches!(gpu, Gpu::Elapsed(_) | Gpu::Paced(true)) { self.budget = (self.budget + 1).min(MOST_WRITES); }
        if mode_hz != self.display_hz { return; }
        if !within(cpu_ns) { self.headroom = false; }
        if gpu == Gpu::Missing { return; }
        let step_ns = self.costs.iter().sum::<u64>().checked_div(self.costs.len() as u64).unwrap_or(0);
        let extra = step_ns * 15 / u64::from(mode_hz.max(1));
        self.headroom = !late && within(cpu_ns) && match gpu { Gpu::Elapsed(ns) => within(ns), gpu => gpu == Gpu::Paced(true) };
        let fits = self.strain > 0 && self.headroom && match gpu { Gpu::Elapsed(ns) => within(ns + extra), gpu => gpu == Gpu::Paced(true) };
        self.strained = if late { self.strained + 1 } else { 0 };
        self.spare = if fits { self.spare + 1 } else { 0 };
        if self.strained >= RATE_FRAMES {
            self.strain = (self.strain + 1).min(2);
            (self.strained, self.spare) = (0, 0);
        } else if self.spare >= RATE_FRAMES {
            self.strain = self.strain.saturating_sub(1);
            (self.strained, self.spare) = (0, 0);
        }
    }
    #[cfg(test)]
    pub(crate) fn timeline_mut(&mut self) -> &mut Timeline { &mut self.state.timeline }
    #[cfg(test)]
    pub(crate) fn request(&mut self, target: SourceTarget, tile: [u32; 2]) {
        if let Some(wet) = self.state.targets.get_mut(&target) { wet.requests.insert(tile); }
    }
    #[cfg(test)]
    pub(crate) fn advance(&mut self, target: SourceTarget, steps: u64) {
        for _ in 0..steps {
            self.state.targets.get_mut(&target).unwrap().stepped += 1;
            self.changed(target);
        }
    }
    #[cfg(test)]
    pub(crate) fn sample(&mut self, target: SourceTarget, change: impl Fn([u32; 2]) -> (f32, u32)) {
        let wet = self.state.targets.get_mut(&target).unwrap();
        let slots: Arc<[_]> = wet.layer.residents().into();
        let mut words = vec![0; slots.iter().map(|&(slot, ..)| slot as usize * 4 + 4).max().unwrap_or(0)];
        for &(slot, tile, _) in slots.iter() {
            let (change, borders) = change(tile);
            (words[slot as usize * 4 + 2], words[slot as usize * 4 + 3]) = (change.to_bits(), borders);
        }
        let sample = Sample { ticket: 0, paper: 0, epoch: wet.epoch, steps: wet.stepped, taken: wet.layer.steps(), slots, words: Some(Some(words.into())) };
        observe(wet, sample, &mut self.state.freezes, &mut self.changes);
    }
    pub(crate) fn wrote(&mut self, target: SourceTarget, tile: [u32; 2]) {
        self.writes += 1;
        let frame = self.frames;
        let Some(wet) = self.stepping_mut(target) else { return };
        let peak = wet.written.get(&tile).and_then(|written| written.peak);
        wet.written.insert(tile, Written { projection: wet.projection, since: wet.stepped, drift: 0., peak, frame, due: None });
        wet.fresh.remove(&tile);
    }
    pub(crate) fn note_due(&mut self, target: SourceTarget) {
        let frame = self.frames;
        let Some(wet) = self.target(target) else { return };
        let due: Vec<_> = wet.layer.tiles().filter(|&tile| wet.written.get(&tile).is_none_or(|written| written.due.is_none()) && wet.due(tile, 0, frame).is_some()).collect();
        if due.is_empty() { return; }
        let Some(wet) = self.stepping_mut(target) else { return };
        for tile in due { wet.written.entry(tile).or_default().due = Some(frame); }
    }
    pub(crate) fn reset(&mut self, target: SourceTarget) {
        if let Some(wet) = self.stepping_mut(target).filter(|wet| !wet.ended) { for written in wet.written.values_mut() { written.projection = 0; } }
    }

    pub(crate) fn end_at(&mut self, target: SourceTarget, pending: RasterIdentity) {
        if let Some(wet) = self.state.targets.get_mut(&target).filter(|wet| !wet.ended) { wet.ending = Some(pending); }
    }
    pub(crate) fn capture(&mut self, target: SourceTarget, revision: &RasterRevision) {
        let identity = revision.identity();
        let Some(wet) = self.stepping_mut(target) else { return };
        wet.captured = Some(identity);
        if wet.ending == Some(identity) { wet.ended = true; }
        let (session, projection) = (wet.session, wet.projection);
        self.note_captures();
        self.state.captures.push(Capture { target, revision: revision.clone(), session, projection });
    }
    pub(crate) fn flushed(&self, target: SourceTarget, revision: &RasterRevision) -> bool {
        self.target(target).is_some_and(|wet| wet.captured == Some(revision.identity()))
    }

    pub(crate) fn forget(&mut self, target: SourceTarget) {
        self.mark(target, None);
        self.retire(target);
    }
    pub(crate) fn close(&mut self, target: SourceTarget) {
        let closed = self.watermark(target).map(|mark| Watermark { closed: true, ..mark });
        self.mark(target, closed);
        self.retire(target);
    }
    pub(crate) fn disown(&mut self, target: SourceTarget) {
        self.unowned.push(target);
        self.close(target);
    }
    fn retire(&mut self, target: SourceTarget) {
        self.touch(target);
        if let Some(wet) = self.state.targets.remove(&target) { self.dropped.push((target, wet.stroke)); }
        if self.capturing(target) {
            self.note_captures();
            self.state.captures.retain(|capture| capture.target != target);
        }
        self.stop_when_dry();
    }

    pub(crate) fn lease(&self, targets: impl IntoIterator<Item = SourceTarget>) -> Lease {
        let lease = Arc::new(LeaseState { targets: targets.into_iter().collect(), cancelled: AtomicBool::new(false) });
        let mut leases = self.leases.lock().unwrap();
        leases.retain(|held| held.strong_count() > 0);
        leases.push(Arc::downgrade(&lease));
        Lease(lease)
    }
    fn leases(&self, target: SourceTarget) -> Vec<Arc<LeaseState>> {
        self.leases.lock().unwrap().iter().filter_map(Weak::upgrade).filter(|lease| lease.targets.contains(&target)).collect()
    }
    pub(crate) fn leased(&self, target: SourceTarget) -> bool { !self.leases(target).is_empty() }
    pub(crate) fn invalidate(&self, target: SourceTarget) {
        for lease in self.leases(target) { lease.cancelled.store(true, Ordering::Release); }
    }

    pub(crate) fn create(&mut self, target: SourceTarget, layer: WetLayer, context: Context, binary: bool, charge: crate::residency::Charge) -> &mut WetTarget {
        self.touch(target);
        self.state.sessions += 1;
        let session = self.state.sessions;
        self.state.targets.entry(target).or_insert(WetTarget {
            layer, look: Look::default(), context, bases: BTreeMap::new(), frozen: false, ending: None, ended: false,
            stroke: StrokeId(0), projection: 0, written: BTreeMap::new(), fresh: BTreeSet::new(), captured: None, freeze: 0, inked: 0, selection: None,
            charge: Arc::new(charge), session, binary, requests: BTreeSet::new(), epoch: 0, dry_since: None, samples: VecDeque::new(), stepped: 0, observed: 0,
        })
    }

    pub(crate) fn inject_batches(&mut self, encoder: &mut CommandEncoder, uploads: &mut crate::Uploads, batches: &[(&DabBatch, usize, &[layer_render::Dab])], now: web_time::Instant)
        -> Result<(), GpuRasterError> {
        let mut active = Vec::new();
        for &(batch, skip, source) in batches {
            let (_, mark) = Watermark::admit(self.watermark(batch.target), batch)?;
            self.mark(batch.target, Some(mark));
            let slice = source.get(skip..).unwrap_or_default();
            if !slice.is_empty() { active.push((batch, slice)); }
        }
        if active.is_empty() { return Ok(()); }
        let target = active[0].0.target;
        let paper = self.state.timeline.paper();
        let wet = self.target_mut(target).ok_or(GpuRasterError::Invariant("a watercolor target has no wet layer"))?;
        let grid = wet.tiles();
        let mut allocated = BTreeSet::new();
        let mut dabs = Vec::new();
        for &(batch, slice) in &active {
            allocated.extend(footprint(slice, true, grid));
            dabs.extend(slice.iter().map(|dab| Dab::of(dab, &batch.style)));
        }
        wet.allocate(encoder, allocated)?;
        for &(_, slice) in &active {
            let fresh: Vec<_> = bake_footprint(slice, grid).filter(|tile| wet.layer.slot(*tile).is_some()).collect();
            wet.fresh.extend(fresh);
        }
        wet.layer.inject(encoder, uploads, &dabs)?;
        for &(batch, _) in &active { wet.stroke = wet.stroke.max(batch.stroke_id); }
        wet.frozen = false;
        wet.dry_since = None;
        wet.epoch += 1;
        wet.inked = paper;
        self.changed(target);
        self.state.timeline.start(now.saturating_duration_since(self.origin).as_nanos() as u64);
        Ok(())
    }

    pub(crate) fn admit_requests(&mut self, encoder: &mut CommandEncoder, target: SourceTarget, admitted: &[[u32; 2]]) -> Result<(), GpuRasterError> {
        if self.target(target).is_none_or(|wet| wet.requests.is_empty() && admitted.is_empty()) { return Ok(()); }
        let wet = self.target_mut(target).unwrap();
        wet.requests.clear();
        if wet.allocate(encoder, admitted.iter().copied())? { self.changed(target); }
        Ok(())
    }

    fn time_steps(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, encoder: &mut CommandEncoder, steps: u64) -> bool {
        if self.timer.is_none() && device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            self.timer = Some(StepTimer { timer: crate::frame_timing::GpuFrameTimer::with_device(device, queue), steps: BTreeMap::new(), next: 0, begun: false });
        }
        let Some(timer) = &mut self.timer else { return false };
        if timer.timer.has_completed() {
            timer.timer.resolve_completed(encoder.prologue());
        }
        let sample = self.costs.is_empty() || self.step_samples.is_multiple_of(STEP_SAMPLE_INTERVAL);
        self.step_samples += 1;
        if !sample {
            timer.begun = false;
            return false;
        }
        timer.next += 1;
        timer.begun = timer.timer.begin_encoded(encoder.diagnostics(), timer.next);
        if timer.begun { timer.steps.insert(timer.next, steps); }
        while timer.steps.len() > TIMED_FRAMES { timer.steps.pop_first(); }
        timer.begun
    }

    pub(crate) fn step(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, uploads: &mut crate::Uploads, encoder: &mut CommandEncoder, now: web_time::Instant)
        -> Result<Vec<SourceTarget>, GpuRasterError> {
        let stepping: Vec<_> = self.state.targets.iter().filter(|(_, wet)| !wet.frozen && !wet.ended).map(|(&target, _)| target).collect();
        let due = if stepping.is_empty() { 0 } else {
            let max_steps = self.max_steps();
            self.state.timeline.due_paced(now.saturating_duration_since(self.origin).as_nanos() as u64 + LOOKAHEAD_NS, self.strain, max_steps)
        };
        if due == 0 { self.stop_when_dry(); return Ok(Vec::new()); }
        let timed = self.time_steps(device, queue, encoder, due);
        for &target in &stepping { self.touch_step(target); }
        for _ in 0..due {
            let tick = self.state.timeline.tick();
            for &target in &stepping {
                let wet = self.state.targets.get_mut(&target).unwrap();
                wet.layer.step(encoder, uploads, tick, wet.look)?;
                wet.stepped += 1;
                self.changed(target);
            }
            self.state.timeline.advance();
        }
        if let Some(timer) = self.timer.as_mut().filter(|_| timed) { timer.timer.end_encoded(encoder.diagnostics()); }
        let paper = self.state.timeline.paper();
        for &target in &stepping {
            let wet = self.state.targets.get_mut(&target).unwrap();
            if paper.saturating_sub(wet.inked) >= FORCED_PAPER { freeze(wet, &mut self.state.freezes); }
        }
        Ok(stepping)
    }

    pub(crate) fn sample_activity(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, targets: &[SourceTarget]) {
        let paper = self.state.timeline.paper();
        for &target in targets {
            if self.state.targets.get(&target).is_some_and(|wet| wet.samples.len() < SAMPLES) {
                self.read_activity(device, encoder, target, paper);
            }
        }
    }

    fn read_activity(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, target: SourceTarget, paper: u64) {
        self.tickets += 1;
        let ticket = self.tickets;
        let wet = self.state.targets.get_mut(&target).unwrap();
        let (readback, size) = wet.layer.sample(encoder);
        wet.samples.push_back(Sample { ticket, paper, epoch: wet.epoch, steps: wet.stepped, taken: wet.layer.steps(), slots: wet.layer.residents().into(), words: None });
        let (session, sender) = (wet.session, self.sender.clone());
        crate::raster::map_then(device, Some(encoder), &readback, size,
            |bytes| Ok(bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect::<Arc<[u32]>>()),
            move |words| { let _ = sender.send(Activity { target, session, ticket, words: words.ok() }); });
    }

    pub(crate) fn receive(&mut self) -> Vec<SourceTarget> {
        let mut timed = [crate::frame_timing::GpuFrameSample::default(); TIMED_FRAMES];
        let costs: Vec<_> = self.timer.as_mut().map_or_else(Vec::new, |timer| {
            let count = timer.timer.take_into(&mut timed);
            timed[..count].iter().filter_map(|sample| Some((timer.steps.remove(&sample.frame)?, sample))).filter(|(_, sample)| sample.status == 1)
                .map(|(steps, sample)| sample.elapsed_ns / steps).collect()
        });
        for cost in costs { self.stepped(cost); }
        while let Ok(activity) = self.receiver.try_recv() {
            let Some(wet) = self.state.targets.get_mut(&activity.target).filter(|wet| wet.session == activity.session) else { continue };
            let Some(sample) = wet.samples.iter_mut().find(|sample| sample.ticket == activity.ticket) else { continue };
            sample.words = Some(activity.words);
        }
        let freezes = &mut self.state.freezes;
        for wet in self.state.targets.values_mut() {
            while wet.samples.front().is_some_and(|sample| sample.words.is_some()) {
                let sample = wet.samples.pop_front().unwrap();
                observe(wet, sample, freezes, &mut self.changes);
            }
        }
        let mut settled = Vec::new();
        let targets = &self.state.targets;
        self.state.captures.retain(|capture| {
            let wash = targets.get(&capture.target).filter(|wet| wet.session == capture.session);
            if capture.revision.failed() {
                if wash.is_some_and(|wet| wet.ended && wet.ending == Some(capture.revision.identity())) { settled.push(capture.target); }
                return false;
            }
            if !capture.revision.host_backed() { return true; }
            if wash.is_some_and(|wet| wet.projection == capture.projection && (wet.frozen || wet.ended)) {
                settled.push(capture.target);
            }
            false
        });
        settled
    }

    pub(crate) fn status(&mut self) -> WetStatus {
        let now = web_time::Instant::now();
        let quiet: Vec<_> = self.still()
            .filter(|(target, freeze)| self.quiet.get(target).is_none_or(|(quiet, at)| quiet != freeze || now.saturating_duration_since(*at) >= QUIET_REPEAT))
            .collect();
        for &(target, freeze) in &quiet { self.quiet.insert(target, (freeze, now)); }
        let targets = &self.state.targets;
        self.quiet.retain(|target, _| targets.contains_key(target));
        WetStatus {
            wet: targets.iter().map(|(&target, wash)| (target, wash.stroke)).collect(), dropped: std::mem::take(&mut self.dropped), quiet,
            unowned: std::mem::take(&mut self.unowned),
        }
    }

    fn stop_when_dry(&mut self) {
        if self.state.targets.values().all(|wet| wet.frozen || wet.ended) { self.state.timeline.stop(); }
    }
}

fn observe(wet: &mut WetTarget, sample: Sample, freezes: &mut u64, changes: &mut Vec<Option<f32>>) {
    let observed = std::mem::replace(&mut wet.observed, sample.steps);
    let Some(Some(words)) = sample.words else {
        wet.dry_since = None;
        for written in wet.written.values_mut() { written.peak = None; }
        return;
    };
    let mut wettest = 0f32;
    let mut add = |slot: u32, change: f32| {
        if changes.len() <= slot as usize { changes.resize(slot as usize + 1, None); }
        *changes[slot as usize].get_or_insert(0.) += change;
    };
    wet.layer.observe(sample.taken);
    for &(slot, tile, generation) in sample.slots.iter() {
        let Some(&[water, edges, change, borders]) = words.get(slot as usize * 4..).and_then(<[u32]>::first_chunk) else { continue };
        if wet.layer.resident(slot) != Some((tile, generation)) { continue; }
        let water = f32::from_bits(water);
        if water == 0. { wet.layer.quiet(slot); }
        wettest = wettest.max(water);
        for bit in (0..4).filter(|bit| edges & (1 << bit) != 0) {
            let Some(neighbour) = wet.neighbour(tile, BORDERS[bit]) else { continue };
            if wet.layer.slot(neighbour).is_none() && !wet.frozen && !wet.ended { wet.requests.insert(neighbour); }
        }
        let change = f32::from_bits(change);
        add(slot, change);
        for slot in (0..BORDERS.len()).filter(|bit| borders & (1 << bit) != 0).filter_map(|bit| wet.layer.slot(wet.neighbour(tile, BORDERS[bit])?)) {
            add(slot, change);
        }
    }
    for (slot, change) in changes.drain(..).enumerate() {
        let (Some(change), Some((tile, _))) = (change, wet.layer.resident(slot as u32)) else { continue };
        let written = wet.written.entry(tile).or_default();
        written.drift += sample.steps.saturating_sub(observed.max(written.since)) as f32 * change;
        written.peak = Some(change);
    }
    if wet.frozen || wet.ended || sample.epoch != wet.epoch { return; }
    if wettest >= SETTLE { wet.dry_since = None; return; }
    let since = *wet.dry_since.get_or_insert(sample.paper);
    if sample.paper.saturating_sub(since) >= SETTLED_PAPER { freeze(wet, freezes); }
}

fn freeze(wet: &mut WetTarget, freezes: &mut u64) {
    *freezes += 1;
    wet.frozen = true;
    wet.freeze = *freezes;
    wet.requests.clear();
}
