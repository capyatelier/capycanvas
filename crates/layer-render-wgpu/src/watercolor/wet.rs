use super::{CoarseForce, Dab, Look, Phase, Timeline, WetLayer, MAX_DV_PER_SAMPLE, SAMPLES, TILE_PIXELS};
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
const MIN_TICKS_PER_SECOND: u64 = 20;
const RATE_FRAMES: u32 = 8;
const TIMED_FRAMES: usize = 8;
const STEP_SAMPLE_INTERVAL: u64 = 8;
const EMA_ALPHA: f64 = 0.25;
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
    pub cold_tiles: BTreeMap<SourceTarget, Vec<[u32; 2]>>,
    pub outputs: Vec<(SourceTarget, [u32; 2])>,
    pub required: Vec<(SourceTarget, [u32; 2])>,
    pub bytes: u64,
    pub growth: u64,
}

#[derive(Clone)]
struct Sample { ticket: u64, paper: u64, epoch: u64, steps: u64, taken: u64, slots: Arc<[(u32, [u32; 2], u32)]>, words: Option<Option<(Arc<[u32]>, bool)>> }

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
    pub(crate) momentum: bool,
    clear_coarse_on_resume: bool,
    requests: BTreeSet<[u32; 2]>,
    epoch: u64,
    dry_since: Option<u64>,
    samples: VecDeque<Sample>,
    stepped: u64,
    observed: u64,
    stroke_velocity: BTreeMap<StrokeId, [f32; 2]>,
    pub(crate) coarse_done_this_frame: bool,
    forces_collected_this_frame: bool,
}

impl WetTarget {
    pub(crate) fn tiles(&self) -> [u32; 2] { tile_grid(self.layer.extent()) }
    #[cfg(test)]
    pub(crate) fn has_stroke_velocity(&self, stroke: StrokeId) -> bool { self.stroke_velocity.contains_key(&stroke) }
    fn neighbour(&self, tile: [u32; 2], [dx, dy]: [i64; 2]) -> Option<[u32; 2]> {
        let at = [i64::from(tile[0]) + dx, i64::from(tile[1]) + dy];
        let inside = |v: i64, n: u32| u32::try_from(v).ok().filter(|v| *v < n);
        let grid = self.tiles();
        Some([inside(at[0], grid[0])?, inside(at[1], grid[1])?])
    }
    pub(crate) fn requested(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.requests.iter().copied().filter(|_| !self.frozen && !self.ended) }
    fn allocate(&mut self, encoder: &mut CommandEncoder, tiles: impl IntoIterator<Item = [u32; 2]>) -> Result<bool, GpuRasterError> {
        let list: Vec<[u32; 2]> = tiles.into_iter().collect();
        let allocated = self.layer.allocate_batch(encoder, &list).ok_or(GpuRasterError::StrokeMemory)?;
        if allocated { self.epoch += 1; }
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
    momentum: bool,
    clear_coarse_on_resume: bool,
}
impl Step {
    fn of(wet: &WetTarget) -> Self {
        Self { phase: wet.layer.phase(), projection: wet.projection, written: wet.written.clone(), fresh: wet.fresh.clone(), captured: wet.captured,
            ended: wet.ended, frozen: (wet.frozen, wet.freeze), samples: wet.samples.len(), stepped: wet.stepped,
            momentum: wet.momentum, clear_coarse_on_resume: wet.clear_coarse_on_resume }
    }
    fn undo(self, wet: &mut WetTarget) {
        wet.layer.set_phase(self.phase);
        (wet.projection, wet.written, wet.fresh, wet.captured, wet.ended, wet.stepped) = (self.projection, self.written, self.fresh, self.captured, self.ended, self.stepped);
        (wet.frozen, wet.freeze) = self.frozen;
        (wet.momentum, wet.clear_coarse_on_resume) = (self.momentum, self.clear_coarse_on_resume);
        wet.samples.truncate(self.samples);
    }
}

enum Prior { Absent, Whole(Box<WetTarget>), Stepped(Box<Step>) }

struct Activity { target: SourceTarget, session: u64, ticket: u64, words: Option<(Arc<[u32]>, bool)> }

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

#[derive(Clone, Default)]
struct Ladder {
    full_per_tile_ns: f64,
    lattice_per_tile_ns: f64,
    non_tick_ns: f64,
}

impl Ladder {
    fn ema(cur: &mut f64, sample: f64) {
        *cur = if *cur == 0.0 { sample } else { *cur * (1.0 - EMA_ALPHA) + sample * EMA_ALPHA };
    }
    fn mean_non_tick_ns(&self) -> u64 { self.non_tick_ns.round() as u64 }
    fn raw_budget_ns(&self, display_hz: u32) -> u64 {
        period_ns(display_hz).saturating_sub(self.mean_non_tick_ns())
    }
    fn note_non_tick(&mut self, ns: u64) { Self::ema(&mut self.non_tick_ns, ns as f64); }
    fn record_step(&mut self, ns: u64, full_momentum: bool, tiles: u32) {
        if ns == 0 { return; }
        let per_tile = ns as f64 / f64::from(tiles.max(1));
        if full_momentum {
            Self::ema(&mut self.full_per_tile_ns, per_tile);
        } else {
            Self::ema(&mut self.lattice_per_tile_ns, per_tile);
        }
    }
    fn predicted_full_ns(&self, tiles: u32) -> u64 {
        (self.full_per_tile_ns * f64::from(tiles.max(1))).round() as u64
    }
    fn predicted_lattice_ns(&self, tiles: u32) -> u64 {
        (self.lattice_per_tile_ns * f64::from(tiles.max(1))).round() as u64
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WashDecision {
    pub momentum: bool,
    pub do_early: bool,
}

#[derive(Clone, Copy, Debug)]
struct FrameDecision {
    stroke_started: bool,
    survives: bool,
    tiles: u32,
    applied: bool,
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
    ladder: Ladder,
}

struct LeaseState { targets: BTreeSet<SourceTarget>, cancelled: AtomicBool }

pub(crate) struct Lease(Arc<LeaseState>);
impl Lease {
    pub(crate) fn cancelled(&self) -> bool { self.0.cancelled.load(Ordering::Acquire) }
}

pub(crate) enum Timing { Awaiting(u64), Elapsed(Option<u64>), Absent, Completion(Arc<OnceLock<web_time::Instant>>) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gpu { Elapsed(u64), Missing, Completed { elapsed_ns: u64, paced: bool } }

struct Observed {
    cpu_ns: u64,
    submitted: web_time::Instant,
    timing: Timing,
    display_hz: u32,
    mode_epoch: u64,
    steps: u64,
    step_full: Option<bool>,
    tiles: u32,
    step_sample: Option<u64>,
    paced_signalled: bool,
}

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
    mode_epoch: u64,
    strain: u8,
    headroom: bool,
    step_samples: u64,
    timer: Option<StepTimer>,
    ladder: Ladder,
    frame_prepared: bool,
    frame_decisions: BTreeMap<SourceTarget, FrameDecision>,
    frame_due: Option<u64>,
    frame_steps: u64,
    frame_step_full: Option<bool>,
    frame_step_tiles: u32,
    frame_step_sample: Option<u64>,
    pending_frame_gpu: BTreeMap<u64, u64>,
    strained: u32,
    spare: u32,
    observed: VecDeque<Observed>,
    changes: Vec<Option<f32>>,
}

#[derive(Clone, Copy)]
struct TimedStep {
    steps: u64,
    has_early: bool,
    step_full: Option<bool>,
    display_hz: u32,
    mode_epoch: u64,
    tiles: u32,
}

struct StepTimer {
    timer: crate::frame_timing::GpuFrameTimer,
    early: crate::frame_timing::GpuFrameTimer,
    steps: BTreeMap<u64, TimedStep>,
    step_results: BTreeMap<u64, Option<u64>>,
    early_results: BTreeMap<u64, Option<u64>>,
    totals: BTreeMap<u64, (u64, u64, TimedStep)>,
    next: u64,
    begun: bool,
    early_begun: bool,
    early_frame: Option<u64>,
    early_missed: bool,
}

impl Default for Wet {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self { state: WetState::default(), staged: None, origin: web_time::Instant::now(), tickets: 0, flat_paper: None,
            sender, receiver, dropped: Vec::new(), unowned: Vec::new(), quiet: BTreeMap::new(), leases: Default::default(), writes: 0, frames: 0,
            budget: FIRST_BUDGET, display_hz: 60, mode_epoch: 0, strain: 0, headroom: false, step_samples: 0, timer: None,
            ladder: Ladder::default(), frame_prepared: false, frame_decisions: BTreeMap::new(), frame_due: None,
            frame_steps: 0, frame_step_full: None, frame_step_tiles: 0,
            frame_step_sample: None, pending_frame_gpu: BTreeMap::new(), strained: 0,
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
        self.frame_prepared = false;
        self.frame_decisions.clear();
        self.frame_due = None;
        self.frame_steps = 0;
        self.frame_step_full = None;
        self.frame_step_tiles = 0;
        self.frame_step_sample = None;
        for wet in self.state.targets.values_mut() {
            wet.coarse_done_this_frame = false;
            wet.forces_collected_this_frame = false;
        }
        if let Some(timer) = &mut self.timer {
            timer.begun = false;
            timer.early_begun = false;
            timer.early_frame = None;
            timer.early_missed = false;
        }
        let state = &self.state;
        self.staged = Some(Snapshot { timeline: state.timeline, projection: state.projection, sessions: state.sessions, freezes: state.freezes, captures: None,
            targets: BTreeMap::new(), ordinals: BTreeMap::new(), reports: [self.dropped.len(), self.unowned.len()],
            ladder: self.ladder.clone() });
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
        self.frame_prepared = false;
        self.frame_decisions.clear();
        if let Some(timer) = self.timer.as_mut() {
            if timer.early_begun {
                timer.early_begun = false;
                timer.early.submitted(queue);
            }
            if timer.begun {
                timer.begun = false;
                timer.timer.submitted(queue);
            }
        }
        if self.staged.take().is_none() { return; }
        for wet in self.state.targets.values_mut() {
            if wet.charge.bytes() != wet.bytes() { wet.charge = Arc::new(tier.charge(wet.bytes())); }
        }
    }
    pub(crate) fn abandon(&mut self) {
        self.frame_prepared = false;
        self.frame_decisions.clear();
        self.frame_due = None;
        self.frame_steps = 0;
        self.frame_step_full = None;
        self.frame_step_tiles = 0;
        self.frame_step_sample = None;
        if let Some(timer) = &mut self.timer {
            timer.begun = false;
            timer.early_begun = false;
            timer.early_frame = None;
            timer.early_missed = false;
        }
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
        self.ladder = snapshot.ladder;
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
        self.mode_epoch += 1;
        self.headroom = false;
        (self.strained, self.spare) = (0, 0);
    }
    fn active_step_ns(&self) -> u64 {
        let mut any_active = false;
        let mut total = 0u64;
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                any_active = true;
                let tiles = wet.layer.tile_count().max(1);
                let est = if wet.momentum {
                    self.ladder.predicted_full_ns(tiles)
                } else {
                    self.ladder.predicted_lattice_ns(tiles)
                };
                total = total.saturating_add(est);
            }
        }
        if any_active { total } else { self.ladder.predicted_full_ns(1) }
    }
    fn raw_tick_budget_ns(&self) -> u64 {
        self.ladder.raw_budget_ns(self.display_hz)
    }
    pub(crate) fn tick_interval(&self) -> u64 {
        let step_ns = self.active_step_ns();
        if step_ns == 0 { return 1; }
        let raw_budget = self.raw_tick_budget_ns();
        if step_ns <= raw_budget { return 1; }
        let max_interval = (u64::from(self.display_hz) / MIN_TICKS_PER_SECOND).max(1);
        if raw_budget == 0 { max_interval } else { step_ns.div_ceil(raw_budget).min(max_interval).max(1) }
    }
    #[cfg(test)]
    fn active_mode(&self) -> (bool, u32) {
        let mut any_active = false;
        let mut any_full = false;
        let mut tiles = 0u32;
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                any_active = true;
                any_full |= wet.momentum;
                tiles = tiles.saturating_add(wet.layer.tile_count());
            }
        }
        if any_active { (any_full, tiles.max(1)) } else { (true, 1) }
    }
    fn decide_down(&mut self, target: SourceTarget, min_tiles: u32) {
        let raw_budget = self.raw_tick_budget_ns();
        let Some((current_momentum, current_tiles)) = self.state.targets.get(&target).map(|wet| (wet.momentum, wet.layer.tile_count())) else { return };
        let tiles = current_tiles.max(min_tiles).max(1);
        let est_full = self.ladder.predicted_full_ns(tiles);
        if current_momentum {
            if est_full > 0 && est_full > raw_budget
                && let Some(wet) = self.target_mut(target)
            {
                wet.momentum = false;
                wet.clear_coarse_on_resume = false;
                wet.layer.clear_pending_coarse();
                wet.stroke_velocity.clear();
            }
        } else if (est_full == 0 || est_full.saturating_mul(5) <= raw_budget.saturating_mul(4))
            && let Some(wet) = self.target_mut(target)
        {
            wet.momentum = true;
            wet.clear_coarse_on_resume = true;
            wet.layer.clear_pending_coarse();
            wet.stroke_velocity.clear();
        }
    }
    fn decide_due(&mut self, now: web_time::Instant) -> u64 {
        if let Some(due) = self.frame_due {
            return due;
        }
        let max_steps = self.max_steps();
        let interval = self.tick_interval();
        let due = self.state.timeline.due_paced(
            now.saturating_duration_since(self.origin).as_nanos() as u64 + LOOKAHEAD_NS,
            self.strain,
            max_steps,
            interval,
        );
        self.frame_due = Some(due);
        due
    }
    pub(crate) fn frame_prepared(&self) -> bool { self.frame_prepared }
    pub(crate) fn mark_frame_prepared(&mut self) { self.frame_prepared = true; }
    pub(crate) fn clear_frame_decision(&mut self, target: SourceTarget) {
        self.frame_decisions.remove(&target);
        self.frame_prepared = false;
    }
    pub(crate) fn has_frame_decision(&self, target: SourceTarget) -> bool {
        self.frame_decisions.contains_key(&target)
    }
    pub(crate) fn frame_survives(&self, target: SourceTarget) -> bool {
        self.frame_decisions.get(&target).is_some_and(|d| d.survives)
    }
    pub(crate) fn decide_frame_target(&mut self, target: SourceTarget, stroke_started: bool, survives: bool, tiles: u32) {
        let mut applied = false;
        if stroke_started && self.state.targets.contains_key(&target) {
            self.decide_down(target, tiles);
            applied = true;
        }
        self.frame_decisions.insert(target, FrameDecision { stroke_started, survives, tiles, applied });
    }
    pub(crate) fn wash_decision(&mut self, target: SourceTarget, now: web_time::Instant) -> WashDecision {
        if let Some(decision) = self.frame_decisions.get_mut(&target)
            && decision.stroke_started
            && !decision.applied
            && self.state.targets.contains_key(&target)
        {
            let tiles = decision.tiles;
            decision.applied = true;
            self.decide_down(target, tiles);
        }
        let survives = self.frame_decisions.get(&target).is_some_and(|d| d.survives);
        let Some(wet) = self.state.targets.get(&target) else {
            return WashDecision { momentum: true, do_early: false };
        };
        let momentum = wet.momentum;
        let coarse_done = wet.coarse_done_this_frame;
        let do_early = if survives {
            let due = self.decide_due(now);
            due > 0 && momentum && !coarse_done
        } else {
            false
        };
        WashDecision { momentum, do_early }
    }
    #[cfg(test)]
    pub(crate) fn stepped(&mut self, step_ns: u64) {
        let (full, tiles) = self.active_mode();
        self.ladder.record_step(step_ns, full, tiles);
    }
    #[cfg(test)]
    pub(crate) fn stepped_tiles(&mut self, step_ns: u64, full_momentum: bool, tiles: u32) {
        self.ladder.record_step(step_ns, full_momentum, tiles);
    }
    #[cfg(test)]
    pub(crate) fn step_costs(&self) -> usize {
        let (full, _) = self.active_mode();
        usize::from(if full { self.ladder.full_per_tile_ns > 0.0 } else { self.ladder.lattice_per_tile_ns > 0.0 })
    }
    #[cfg(test)]
    pub(crate) fn newest_cpu_ns(&self) -> Option<u64> { self.observed.back().map(|observed| observed.cpu_ns) }
    pub(crate) fn submitted_frame(&mut self, begun: web_time::Instant, timing: Timing) {
        let submitted = web_time::Instant::now();
        let steps = std::mem::take(&mut self.frame_steps);
        let step_full = self.frame_step_full.take();
        let tiles = std::mem::take(&mut self.frame_step_tiles);
        let step_sample = self.frame_step_sample.take();
        self.observed.push_back(Observed {
            cpu_ns: submitted.saturating_duration_since(begun).as_nanos() as u64,
            submitted,
            timing,
            display_hz: self.display_hz,
            mode_epoch: self.mode_epoch,
            steps,
            step_full,
            tiles,
            step_sample,
            paced_signalled: false,
        });
    }
    pub(crate) fn observe(&mut self, samples: Vec<(u64, Option<u64>)>, now: web_time::Instant) {
        self.drain_step_timer();
        for (frame, elapsed) in samples {
            let awaiting = self.observed.iter_mut().find(|observed| matches!(observed.timing, Timing::Awaiting(awaited) if awaited == frame));
            if let Some(observed) = awaiting { observed.timing = Timing::Elapsed(elapsed); }
        }
        while !self.observed.is_empty() {
            let queued = self.observed.len();
            let front = self.observed.front_mut().unwrap();
            let (overdue, period_ns) = (queued > TIMED_FRAMES, period_ns(front.display_hz));
            let lag = |done: web_time::Instant, submitted: web_time::Instant| done.saturating_duration_since(submitted).as_nanos() as u64;
            let gpu = match &front.timing {
                Timing::Elapsed(Some(ns)) => Gpu::Elapsed(*ns),
                Timing::Elapsed(None) | Timing::Absent => Gpu::Missing,
                Timing::Awaiting(_) => break,
                Timing::Completion(done) => match done.get() {
                    Some(&done) => {
                        let elapsed_ns = lag(done, front.submitted);
                        Gpu::Completed { elapsed_ns, paced: !over(elapsed_ns, period_ns) }
                    }
                    None => {
                        let elapsed_ns = lag(now, front.submitted);
                        if !front.paced_signalled && (overdue || over(elapsed_ns, period_ns)) {
                            front.paced_signalled = true;
                            let (cpu_ns, display_hz, mode_epoch) = (front.cpu_ns, front.display_hz, front.mode_epoch);
                            let same_mode = mode_epoch == self.mode_epoch && display_hz == self.display_hz;
                            self.judge(cpu_ns, Gpu::Completed { elapsed_ns: elapsed_ns.max(period_ns), paced: false }, display_hz, same_mode);
                        }
                        if queued > TIMED_FRAMES * 4 {
                            self.observed.pop_front();
                            continue;
                        }
                        break;
                    }
                },
            };
            let Observed { cpu_ns, display_hz, mode_epoch, steps, step_full, tiles, step_sample, paced_signalled, .. } = self.observed.pop_front().unwrap();
            let same_mode = mode_epoch == self.mode_epoch && display_hz == self.display_hz;
            if same_mode {
                match gpu {
                    Gpu::Elapsed(gpu_ns) => {
                        if steps == 0 {
                            self.ladder.note_non_tick(gpu_ns);
                        } else if let Some(id) = step_sample {
                            if let Some((total_ns, per_step_ns, info)) = self.timer.as_mut().and_then(|timer| timer.totals.remove(&id)) {
                                self.ladder.note_non_tick(gpu_ns.saturating_sub(total_ns));
                                if let Some(full) = info.step_full {
                                    self.ladder.record_step(per_step_ns, full, info.tiles);
                                }
                            } else {
                                self.pending_frame_gpu.insert(id, gpu_ns);
                                while self.pending_frame_gpu.len() > TIMED_FRAMES { self.pending_frame_gpu.pop_first(); }
                            }
                        }
                    }
                    Gpu::Completed { elapsed_ns, .. } => {
                        if steps == 0 {
                            self.ladder.note_non_tick(elapsed_ns);
                        } else if let Some(full) = step_full {
                            let est = elapsed_ns.saturating_sub(self.ladder.mean_non_tick_ns()) / steps;
                            self.ladder.record_step(est.max(1), full, tiles);
                        }
                    }
                    Gpu::Missing => {
                        if let Some(id) = step_sample
                            && let Some(timer) = self.timer.as_mut()
                        {
                            timer.totals.remove(&id);
                        }
                    }
                }
            }
            if !paced_signalled {
                self.judge(cpu_ns, gpu, display_hz, same_mode);
            }
        }
    }
    fn max_steps(&self) -> u64 {
        let step_ns = self.active_step_ns();
        let period = period_ns(self.display_hz);
        let raw_budget = self.raw_tick_budget_ns();
        if self.strain > 0 || self.strained > 0 || !self.headroom || step_ns * 2 > raw_budget.min(period / 2) {
            1
        } else {
            super::timeline::MAX_STEPS_PER_FRAME
        }
    }
    #[cfg(test)]
    pub(crate) fn due_for(&mut self, present_ns: u64) -> u64 {
        let limit = self.max_steps();
        let interval = self.tick_interval();
        self.state.timeline.due_paced(present_ns, self.strain, limit, interval)
    }
    #[cfg(test)]
    pub(crate) fn timed(&mut self, cpu_ns: u64, gpu: Gpu) {
        self.judge(cpu_ns, gpu, self.display_hz, true);
    }
    #[cfg(test)]
    pub(crate) fn timed_with_steps(&mut self, cpu_ns: u64, gpu: Gpu, steps: u64) {
        let (full, tiles) = self.active_mode();
        if let Gpu::Elapsed(gpu_ns) | Gpu::Completed { elapsed_ns: gpu_ns, .. } = gpu {
            if steps == 0 {
                self.ladder.note_non_tick(gpu_ns);
            } else {
                let step_ns = self.active_step_ns();
                if step_ns > 0 && matches!(gpu, Gpu::Elapsed(_)) {
                    let non_tick = gpu_ns.saturating_sub(step_ns.saturating_mul(steps));
                    self.ladder.note_non_tick(non_tick);
                } else {
                    let est = gpu_ns.saturating_sub(self.ladder.mean_non_tick_ns()) / steps;
                    self.ladder.record_step(est.max(1), full, tiles);
                }
            }
        }
        self.judge(cpu_ns, gpu, self.display_hz, true);
    }
    fn judge(&mut self, cpu_ns: u64, gpu: Gpu, mode_hz: u32, same_mode: bool) {
        let period_ns = period_ns(mode_hz);
        let within = |ns: u64| ns * 10 < period_ns * 7;
        let late = over(cpu_ns, period_ns)
            || matches!(gpu, Gpu::Elapsed(ns) if over(ns, period_ns));
        let completion_late = matches!(gpu, Gpu::Completed { paced: false, .. });
        if late { self.budget = self.budget.div_ceil(2).max(FEWEST_WRITES); }
        else if matches!(gpu, Gpu::Elapsed(_) | Gpu::Completed { paced: true, .. }) {
            self.budget = (self.budget + 1).min(MOST_WRITES);
        }
        if !same_mode { return; }
        if !within(cpu_ns) { self.headroom = false; }
        if gpu == Gpu::Missing { return; }
        let step_ns = self.active_step_ns();
        let extra = step_ns * 15 / u64::from(mode_hz.max(1));
        self.headroom = !late && !completion_late && within(cpu_ns) && match gpu {
            Gpu::Elapsed(ns) | Gpu::Completed { elapsed_ns: ns, .. } => within(ns),
            Gpu::Missing => false,
        };
        let fits = self.strain > 0 && self.headroom && match gpu {
            Gpu::Elapsed(ns) | Gpu::Completed { elapsed_ns: ns, .. } => within(ns + extra),
            Gpu::Missing => false,
        };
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
        let mut words = vec![0; slots.iter().map(|&(slot, ..)| slot as usize * 5 + 5).max().unwrap_or(0)];
        for &(slot, tile, _) in slots.iter() {
            let (change, borders) = change(tile);
            (words[slot as usize * 5 + 2], words[slot as usize * 5 + 3]) = (change.to_bits(), borders);
        }
        let sample = Sample { ticket: 0, paper: 0, epoch: wet.epoch, steps: wet.stepped, taken: wet.layer.steps(), slots, words: Some(Some((words.into(), false))) };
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
            charge: Arc::new(charge), session, binary, momentum: true, clear_coarse_on_resume: false,
            requests: BTreeSet::new(), epoch: 0, dry_since: None, samples: VecDeque::new(), stepped: 0, observed: 0,
            stroke_velocity: BTreeMap::new(), coarse_done_this_frame: false, forces_collected_this_frame: false,
        })
    }

    fn wants_step_sample(&self) -> bool {
        let mut any_full = false;
        let mut any_lattice = false;
        for wet in self.state.targets.values() {
            if !wet.frozen && !wet.ended {
                if wet.momentum { any_full = true; } else { any_lattice = true; }
            }
        }
        let empty = (any_full && self.ladder.full_per_tile_ns == 0.0)
            || (any_lattice && self.ladder.lattice_per_tile_ns == 0.0)
            || (!any_full && !any_lattice && self.ladder.full_per_tile_ns == 0.0);
        let interval = if self.tick_interval() > 1 || any_lattice { 1 } else { STEP_SAMPLE_INTERVAL };
        empty || self.step_samples.is_multiple_of(interval)
    }

    fn ensure_timer(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, encoder: &mut CommandEncoder) -> Option<&mut StepTimer> {
        if self.timer.is_none() && device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            self.timer = Some(StepTimer {
                timer: crate::frame_timing::GpuFrameTimer::with_device(device, queue),
                early: crate::frame_timing::GpuFrameTimer::with_device(device, queue),
                steps: BTreeMap::new(),
                step_results: BTreeMap::new(),
                early_results: BTreeMap::new(),
                totals: BTreeMap::new(),
                next: 0,
                begun: false,
                early_begun: false,
                early_frame: None,
                early_missed: false,
            });
        }
        let timer = self.timer.as_mut()?;
        if timer.timer.has_completed() { timer.timer.resolve_completed(encoder.prologue()); }
        if timer.early.has_completed() { timer.early.resolve_completed(encoder.prologue()); }
        Some(timer)
    }

    fn begin_early_coarse(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, encoder: &mut CommandEncoder) -> bool {
        let want = self.wants_step_sample();
        let Some(timer) = self.ensure_timer(device, queue, encoder) else { return false };
        if timer.early_frame.is_some() || !want {
            timer.early_missed = true;
            return false;
        }
        timer.next += 1;
        let id = timer.next;
        if timer.early.begin_encoded(encoder.diagnostics(), id) {
            timer.early_begun = true;
            timer.early_frame = Some(id);
            true
        } else {
            timer.early_missed = true;
            false
        }
    }

    fn end_early_coarse(&mut self, encoder: &mut CommandEncoder) {
        if let Some(timer) = self.timer.as_mut() {
            timer.early.end_encoded(encoder.diagnostics());
        }
    }

    pub(crate) fn reserve_capacity(
        &mut self,
        encoder: &mut CommandEncoder,
        target: SourceTarget,
        batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        later_batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        planned_growth: &[[u32; 2]],
    ) -> Result<(), GpuRasterError> {
        let Some(wet) = self.target_mut(target) else { return Ok(()) };
        let grid = wet.tiles();
        let mut tiles = BTreeSet::new();
        for &(_, skip, source) in batches.iter().chain(later_batches.iter()) {
            let slice = source.get(skip..).unwrap_or_default();
            if !slice.is_empty() {
                tiles.extend(footprint(slice, true, grid));
            }
        }
        tiles.extend(planned_growth.iter().copied());
        if !tiles.is_empty() {
            let list: Vec<[u32; 2]> = tiles.into_iter().collect();
            let _ = wet.layer.reserve_capacity(encoder, &list);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn inject_batches(
        &mut self,
        device: &PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut CommandEncoder,
        uploads: &mut crate::Uploads,
        batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        extra_batches: &[(&DabBatch, usize, &[layer_render::Dab])],
        now: web_time::Instant,
        decision: WashDecision,
    ) -> Result<(), GpuRasterError> {
        let mut active = Vec::new();
        let mut ended = Vec::new();
        for &(batch, skip, source) in batches {
            let prev = self.watermark(batch.target);
            let (_, mark) = Watermark::admit(prev, batch)?;
            self.mark(batch.target, Some(mark));
            let slice = source.get(skip..).unwrap_or_default();
            if !slice.is_empty() {
                active.push((batch, slice));
            }
            if batch.stroke_end { ended.push((batch.target, batch.stroke_id)); }
        }
        if !active.is_empty() {
            let target = active[0].0.target;
            let paper = self.state.timeline.paper();
            let momentum = decision.momentum;
            let do_early = decision.do_early && self.state.targets.get(&target).is_some_and(|wet| !wet.coarse_done_this_frame);
            {
                let wet = self.target_mut(target).ok_or(GpuRasterError::Invariant("a watercolor target has no wet layer"))?;
                if momentum && wet.clear_coarse_on_resume {
                    wet.clear_coarse_on_resume = false;
                    wet.layer.clear_coarse_velocity(encoder);
                    wet.stroke_velocity.clear();
                }
                let grid = wet.tiles();
                let mut allocated = BTreeSet::new();
                for &(_, slice) in &active {
                    allocated.extend(footprint(slice, true, grid));
                }
                if do_early {
                    for &(_, skip, source) in extra_batches {
                        let slice = source.get(skip..).unwrap_or_default();
                        if !slice.is_empty() { allocated.extend(footprint(slice, true, grid)); }
                    }
                }
                if momentum && !wet.forces_collected_this_frame {
                    let mut forces = Vec::new();
                    let extra_slice = if do_early { extra_batches } else { &[] };
                    for &(batch, skip, source) in batches.iter().chain(extra_slice.iter()) {
                        let slice = source.get(skip..).unwrap_or_default();
                        if !slice.is_empty() {
                            let mut prev_v = wet.stroke_velocity.get(&batch.stroke_id).copied();
                            for dab in slice.iter().filter(|dab| dab.flow > 0.) {
                                let dt_samples = if dab.previous_contact[0] > 0.0 {
                                    (dab.previous_contact[0] * 240.0).clamp(0.01, 4.0)
                                } else {
                                    1.0
                                };
                                let v_inst = [dab.motion[0] * 0.25 / dt_samples, dab.motion[1] * 0.25 / dt_samples];
                                if !v_inst[0].is_finite() || !v_inst[1].is_finite() { continue; }
                                let old_v = prev_v.unwrap_or([0.0, 0.0]);
                                let alpha = 1.0 - 0.6_f32.powf(dt_samples);
                                let v = [
                                    old_v[0] + alpha * (v_inst[0] - old_v[0]),
                                    old_v[1] + alpha * (v_inst[1] - old_v[1]),
                                ];
                                if v[0].hypot(v[1]) > 1e-4 {
                                    let center = [dab.center.x * 0.25, dab.center.y * 0.25];
                                    let p = dab.contact[0].clamp(0.0, 1.0);
                                    let r_base = (dab.radii[0] * dab.radii[1]).sqrt() * 0.25;
                                    let r = r_base * (0.25 + 0.75 * p);
                                    let rb = r * (0.85 + 0.25 * p);
                                    let speed_elong = (0.6 * (v[0].hypot(v[1]) / 0.5).min(1.0)).min(1.2);
                                    let lp = rb * (0.85 + 1.1 * speed_elong * (0.6 + 0.6 * p));
                                    let radius = (rb * lp).sqrt();
                                    forces.push(CoarseForce::from_velocity_step(center, radius, v, prev_v, dt_samples, Some(MAX_DV_PER_SAMPLE)));
                                    prev_v = Some(v);
                                } else {
                                    prev_v = None;
                                }
                            }
                            if let Some(v) = prev_v {
                                wet.stroke_velocity.insert(batch.stroke_id, v);
                            }
                        }
                        if batch.stroke_end {
                            wet.stroke_velocity.remove(&batch.stroke_id);
                        }
                    }
                    wet.layer.push_coarse_forces(&forces);
                    if do_early { wet.forces_collected_this_frame = true; }
                } else if !momentum {
                    for &(batch, _, _) in batches {
                        if batch.stroke_end {
                            wet.stroke_velocity.remove(&batch.stroke_id);
                        }
                    }
                }
                wet.allocate(encoder, allocated)?;
                for &(_, slice) in &active {
                    let fresh: Vec<_> = bake_footprint(slice, grid).filter(|tile| wet.layer.slot(*tile).is_some()).collect();
                    wet.fresh.extend(fresh);
                }
            }
            if do_early {
                let timed = self.begin_early_coarse(device, queue, encoder);
                let wet = self.state.targets.get_mut(&target).unwrap();
                wet.layer.step_coarse(encoder, uploads)?;
                wet.coarse_done_this_frame = true;
                if timed { self.end_early_coarse(encoder); }
            }
            {
                let wet = self.state.targets.get_mut(&target).unwrap();
                let mut dabs = Vec::new();
                for &(batch, slice) in &active {
                    dabs.extend(slice.iter().map(|dab| Dab::of(dab, &batch.style)));
                }
                wet.layer.inject(encoder, uploads, &dabs)?;
                for &(batch, _) in &active { wet.stroke = wet.stroke.max(batch.stroke_id); }
                wet.frozen = false;
                wet.dry_since = None;
                wet.epoch += 1;
                wet.inked = paper;
            }
            self.changed(target);
            self.state.timeline.start(now.saturating_duration_since(self.origin).as_nanos() as u64);
        } else {
            for (target, stroke_id) in ended {
                if let Some(wet) = self.target_mut(target)
                    && !wet.forces_collected_this_frame
                {
                    wet.stroke_velocity.remove(&stroke_id);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn admit_requests(&mut self, encoder: &mut CommandEncoder, target: SourceTarget, admitted: &[[u32; 2]]) -> Result<(), GpuRasterError> {
        if self.target(target).is_none_or(|wet| wet.requests.is_empty() && admitted.is_empty()) { return Ok(()); }
        let wet = self.target_mut(target).unwrap();
        wet.requests.clear();
        if wet.allocate(encoder, admitted.iter().copied())? { self.changed(target); }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn time_steps(
        &mut self,
        device: &PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut CommandEncoder,
        steps: u64,
        any_early: bool,
        step_full: Option<bool>,
        tiles: u32,
    ) -> bool {
        let sample = self.wants_step_sample();
        self.step_samples += 1;
        let display_hz = self.display_hz;
        let mode_epoch = self.mode_epoch;
        let Some(timer) = self.ensure_timer(device, queue, encoder) else { return false };
        if !sample {
            timer.begun = false;
            return false;
        }
        let id = if any_early {
            let Some(early_id) = timer.early_frame.filter(|_| !timer.early_missed) else {
                timer.begun = false;
                return false;
            };
            early_id
        } else {
            timer.next += 1;
            timer.next
        };
        timer.begun = timer.timer.begin_encoded(encoder.diagnostics(), id);
        if timer.begun {
            timer.steps.insert(id, TimedStep { steps, has_early: any_early, step_full, display_hz, mode_epoch, tiles });
            while timer.steps.len() > TIMED_FRAMES { timer.steps.pop_first(); }
            self.frame_step_sample = Some(id);
            true
        } else {
            false
        }
    }

    pub(crate) fn step(&mut self, device: &PipelineDevice, queue: &wgpu::Queue, uploads: &mut crate::Uploads, encoder: &mut CommandEncoder, now: web_time::Instant)
        -> Result<Vec<SourceTarget>, GpuRasterError> {
        if let Some(timer) = self.timer.as_mut() {
            if timer.timer.has_completed() { timer.timer.resolve_completed(encoder.prologue()); }
            if timer.early.has_completed() { timer.early.resolve_completed(encoder.prologue()); }
        }
        let stepping: Vec<_> = self.state.targets.iter().filter(|(_, wet)| !wet.frozen && !wet.ended).map(|(&target, _)| target).collect();
        let due = if stepping.is_empty() {
            self.frame_due = None;
            0
        } else {
            self.frame_due.take().unwrap_or_else(|| self.decide_due(now))
        };
        let mut any_full = false;
        let mut any_lattice = false;
        let mut stepped_tiles = 0u32;
        for &target in &stepping {
            if let Some(wet) = self.state.targets.get(&target) {
                if wet.momentum { any_full = true; } else { any_lattice = true; }
                stepped_tiles = stepped_tiles.saturating_add(wet.layer.tile_count());
            }
        }
        let step_full = match (any_full, any_lattice) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        };
        self.frame_steps = due;
        self.frame_step_full = step_full;
        self.frame_step_tiles = stepped_tiles;
        if due == 0 { self.stop_when_dry(); return Ok(Vec::new()); }
        let any_early = stepping.iter().any(|target| self.state.targets.get(target).is_some_and(|wet| wet.coarse_done_this_frame));
        let timed = self.time_steps(device, queue, encoder, due, any_early, step_full, stepped_tiles);
        for &target in &stepping { self.touch_step(target); }
        for &target in &stepping {
            let wet = self.state.targets.get_mut(&target).unwrap();
            if wet.momentum && wet.clear_coarse_on_resume {
                wet.clear_coarse_on_resume = false;
                wet.layer.clear_coarse_velocity(encoder);
            }
        }
        for step_i in 0..due {
            let tick = self.state.timeline.tick();
            for &target in &stepping {
                let wet = self.state.targets.get_mut(&target).unwrap();
                if !wet.momentum || (step_i == 0 && std::mem::take(&mut wet.coarse_done_this_frame)) {
                    wet.layer.step_lattice(encoder, uploads, tick, wet.look)?;
                } else {
                    wet.layer.step(encoder, uploads, tick, wet.look)?;
                }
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
            |bytes| {
                let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
                let split = words.len().saturating_sub(4);
                let coarse_moving = words.get(split + 1).copied().unwrap_or(0) != 0;
                Ok((words[..split].into(), coarse_moving))
            },
            move |words| { let _ = sender.send(Activity { target, session, ticket, words: words.ok() }); });
    }

    fn drain_step_timer(&mut self) {
        let mut timed = [crate::frame_timing::GpuFrameSample::default(); TIMED_FRAMES];
        let ready_costs: Vec<(u64, u64, u64, TimedStep)> = self.timer.as_mut().map_or_else(Vec::new, |timer| {
            let count = timer.timer.take_into(&mut timed);
            for sample in &timed[..count] {
                if timer.steps.contains_key(&sample.frame) {
                    timer.step_results.insert(sample.frame, (sample.status == 1).then_some(sample.elapsed_ns));
                }
            }
            let ecount = timer.early.take_into(&mut timed);
            for sample in &timed[..ecount] {
                if timer.steps.contains_key(&sample.frame) {
                    timer.early_results.insert(sample.frame, (sample.status == 1).then_some(sample.elapsed_ns));
                }
            }
            let ready: Vec<u64> = timer.steps.iter().filter_map(|(&frame, info)| {
                (timer.step_results.contains_key(&frame) && (!info.has_early || timer.early_results.contains_key(&frame))).then_some(frame)
            }).collect();
            let mut out = Vec::new();
            for frame in ready {
                let info = timer.steps.remove(&frame).unwrap();
                let step_ns = timer.step_results.remove(&frame).flatten();
                let early_ns = if info.has_early { timer.early_results.remove(&frame).flatten() } else { Some(0) };
                if let (Some(s), Some(e)) = (step_ns, early_ns) {
                    let total_ns = s.saturating_add(e);
                    out.push((frame, total_ns, total_ns / info.steps, info));
                }
            }
            timer.step_results.retain(|frame, _| timer.steps.contains_key(frame));
            timer.early_results.retain(|frame, _| timer.steps.contains_key(frame));
            out
        });
        for (frame, total_ns, per_step_ns, info) in ready_costs {
            if info.mode_epoch != self.mode_epoch || info.display_hz != self.display_hz {
                self.pending_frame_gpu.remove(&frame);
                continue;
            }
            if let Some(gpu_ns) = self.pending_frame_gpu.remove(&frame) {
                self.ladder.note_non_tick(gpu_ns.saturating_sub(total_ns));
                if let Some(full) = info.step_full {
                    self.ladder.record_step(per_step_ns, full, info.tiles);
                }
            } else if let Some(timer) = self.timer.as_mut() {
                timer.totals.insert(frame, (total_ns, per_step_ns, info));
                while timer.totals.len() > TIMED_FRAMES { timer.totals.pop_first(); }
            }
        }
    }

    pub(crate) fn receive(&mut self) -> Vec<SourceTarget> {
        self.drain_step_timer();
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
        if self.state.targets.values().all(|wet| wet.frozen || wet.ended) {
            self.state.timeline.stop();
        }
    }
}

fn observe(wet: &mut WetTarget, sample: Sample, freezes: &mut u64, changes: &mut Vec<Option<f32>>) {
    let observed = std::mem::replace(&mut wet.observed, sample.steps);
    let Some(Some((words, coarse_moving))) = sample.words else {
        wet.dry_since = None;
        for written in wet.written.values_mut() { written.peak = None; }
        return;
    };
    if sample.epoch == wet.epoch && !coarse_moving {
        wet.layer.set_coarse_moving(false);
    }
    let mut wettest = 0f32;
    let mut add = |slot: u32, change: f32| {
        if changes.len() <= slot as usize { changes.resize(slot as usize + 1, None); }
        *changes[slot as usize].get_or_insert(0.) += change;
    };
    wet.layer.observe(sample.taken);
    for &(slot, tile, generation) in sample.slots.iter() {
        let Some(&[water, edges, step_change, borders, carry_change]) = words.get(slot as usize * 5..).and_then(<[u32]>::first_chunk) else { continue };
        if wet.layer.resident(slot) != Some((tile, generation)) { continue; }
        let water = f32::from_bits(water);
        if water == 0. { wet.layer.quiet(slot); }
        wettest = wettest.max(water);
        for bit in (0..4).filter(|bit| edges & (1 << bit) != 0) {
            let Some(neighbour) = wet.neighbour(tile, BORDERS[bit]) else { continue };
            if wet.layer.slot(neighbour).is_none() && !wet.frozen && !wet.ended { wet.requests.insert(neighbour); }
        }
        let change = f32::from_bits(step_change) + f32::from_bits(carry_change);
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
