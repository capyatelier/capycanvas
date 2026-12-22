//! Device-time recognition for a single contact scope.

mod clock;
mod motion;
pub use clock::DeviceMillisClock;
pub use motion::{Axis, PairMotion, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase { Down, Move, Up, Cancel }

pub const DEFAULT_SLOP: f32 = 8.0;
pub const DEFAULT_HOLD_MS: u32 = 400;
pub const DEFAULT_DOUBLE_TAP_MS: u32 = 300;
pub const MIN_DOUBLE_TAP_MS: u32 = 40;
pub const MIN_DOUBLE_TAP_NS: u64 = MIN_DOUBLE_TAP_MS as u64 * 1_000_000;
pub const DEFAULT_DOUBLE_TAP_NS: u64 = DEFAULT_DOUBLE_TAP_MS as u64 * 1_000_000;
pub const CHORD_MS: u32 = 500;
pub const CHORD_NS: u64 = CHORD_MS as u64 * 1_000_000;
pub const DEFAULT_DOUBLE_CLICK_NS: u64 = 350_000_000;
const SCRUB_WINDOW_NS: u64 = 2_000_000_000;
const SCRUB_LEG_SLOP_SCALE: f32 = 2.0;
const SCRUB_TRANSVERSE_SLOP_SCALE: f32 = 3.0;

pub fn within_tap_slop(origin: [f32; 2], position: [f32; 2], slop: f32) -> bool {
    let dist = (position[0] - origin[0]).hypot(position[1] - origin[1]);
    dist.is_finite() && dist <= slop
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TapDevice { Mouse, Pen, Touch }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapClock { DownToDown, UpToDown, UpToUp }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TapSlop { None, Strict(f32), Inclusive(f32) }

impl TapSlop {
    pub fn allows_dist(self, dist: f32) -> bool {
        dist.is_finite() && match self { Self::None => true, Self::Strict(s) => dist < s, Self::Inclusive(s) => dist <= s }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapSpec {
    pub clock: TapClock,
    pub min_gap_ns: u64,
    pub max_gap_ns: u64,
    pub distance: f32,
    pub inclusive_distance: bool,
    pub slop: TapSlop,
    pub max_count: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapHit { pub count: u8, pub first: [f32; 2], pub down: [f32; 2] }

#[derive(Clone, Debug)]
struct TapSeed<K> { key: K, device: TapDevice, first: [f32; 2], time_ns: u64, count: u8 }

#[derive(Clone, Debug)]
struct PendingTap<K> {
    key: K, device: TapDevice, source_id: u64, down_pos: [f32; 2], last_ns: u64, max_dist: f32, moved: bool, next_count: u8, spec: TapSpec,
}

#[derive(Clone, Debug)]
pub struct TapRelease<K> { pub hit: Option<TapHit>, seed: Option<TapSeed<K>>, drop_seed_on_reject: bool }

impl<K> TapRelease<K> {
    const fn empty() -> Self { Self { hit: None, seed: None, drop_seed_on_reject: false } }
}

#[derive(Clone, Debug)]
pub struct TapSequence<K> { seed: Option<TapSeed<K>>, pending: Option<PendingTap<K>> }

impl<K> Default for TapSequence<K> {
    fn default() -> Self { Self::new() }
}

impl<K> TapSequence<K> {
    pub const fn new() -> Self { Self { seed: None, pending: None } }
    pub fn clear(&mut self) { self.seed = None; self.pending = None; }
    pub fn clear_seed(&mut self) { self.seed = None; }
    pub fn seed_key(&self) -> Option<&K> { self.seed.as_ref().map(|seed| &seed.key) }
    pub fn pending_key(&self) -> Option<&K> { self.pending.as_ref().map(|pending| &pending.key) }
    pub fn has_pending(&self, device: TapDevice, source_id: u64) -> bool {
        self.pending.as_ref().is_some_and(|p| p.device == device && p.source_id == source_id)
    }

    fn new_pending(key: K, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64, next_count: u8, spec: TapSpec) -> PendingTap<K> {
        PendingTap { key, device, source_id, down_pos: pos, last_ns: time_ns, max_dist: 0.0, moved: false, next_count, spec }
    }

    fn within_cap(count: u8, max_count: u8) -> bool { max_count == 0 || count < max_count }

    pub fn set_pending_slop(&mut self, device: TapDevice, source_id: u64, slop: TapSlop) {
        let Some(p) = self.pending.as_mut().filter(|p| p.device == device && p.source_id == source_id) else { return };
        p.spec.slop = slop;
        if !slop.allows_dist(p.max_dist) { p.moved = true; self.seed = None; }
    }

    pub fn down(&mut self, key: K, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64, spec: TapSpec) -> Option<TapHit>
    where K: Clone + PartialEq {
        if self.pending.take().is_some() { self.seed = None; }
        if !pos[0].is_finite() || !pos[1].is_finite() || self.seed.as_ref().is_some_and(|s| time_ns < s.time_ns) {
            self.seed = None;
            return None;
        }
        let matched = self.seed.as_ref().filter(|s| Self::matches_seed(s, &key, device, pos, time_ns, spec))
            .map(|s| (s.count.saturating_add(1), s.first));
        if spec.clock == TapClock::UpToUp {
            if matched.is_none() { self.seed = None; }
            self.pending = Some(Self::new_pending(key, device, source_id, pos, time_ns, 1, spec));
            return None;
        }
        let (count, hit) = match matched {
            Some((c, first)) => (c, Some(TapHit { count: c, first, down: pos })),
            None => (1, None),
        };
        let keep = hit.is_none() || Self::within_cap(count, spec.max_count);
        self.seed = (spec.clock == TapClock::DownToDown && keep)
            .then(|| TapSeed { key: key.clone(), device, first: pos, time_ns, count });
        if keep { self.pending = Some(Self::new_pending(key, device, source_id, pos, time_ns, count, spec)); }
        hit
    }

    pub fn decline_down(&mut self, key: K, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64, spec: TapSpec) {
        self.seed = None;
        if pos[0].is_finite() && pos[1].is_finite() { self.pending = Some(Self::new_pending(key, device, source_id, pos, time_ns, 1, spec)); }
    }

    pub fn moved(&mut self, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64) {
        let Some(p) = self.pending.as_mut().filter(|p| p.device == device && p.source_id == source_id) else { return };
        let dist = (pos[0] - p.down_pos[0]).hypot(pos[1] - p.down_pos[1]);
        if !pos[0].is_finite() || !pos[1].is_finite() || !dist.is_finite() || time_ns < p.last_ns {
            (p.moved, self.seed) = (true, None);
        } else {
            (p.max_dist, p.last_ns) = (p.max_dist.max(dist), time_ns);
            if !p.spec.slop.allows_dist(p.max_dist) { (p.moved, self.seed) = (true, None); }
        }
    }

    pub fn finish_up(&mut self, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64, eligible: bool) -> TapRelease<K>
    where K: PartialEq {
        if !self.has_pending(device, source_id) { return TapRelease::empty(); }
        let Some(p) = self.pending.take() else { return TapRelease::empty() };
        let dist = (pos[0] - p.down_pos[0]).hypot(pos[1] - p.down_pos[1]);
        if !eligible || p.moved || !pos[0].is_finite() || !pos[1].is_finite() || time_ns < p.last_ns || !p.spec.slop.allows_dist(dist) {
            self.seed = None;
            return TapRelease::empty();
        }
        if p.spec.clock == TapClock::DownToDown { return TapRelease { hit: None, seed: None, drop_seed_on_reject: true }; }
        if p.spec.clock == TapClock::UpToUp
            && let Some(seed) = self.seed.as_ref().filter(|s| Self::matches_seed(s, &p.key, p.device, p.down_pos, time_ns, p.spec))
        {
            let hit = TapHit { count: seed.count.saturating_add(1), first: seed.first, down: p.down_pos };
            self.seed = None;
            return TapRelease { hit: Some(hit), seed: None, drop_seed_on_reject: false };
        }
        if self.seed.as_ref().is_some_and(|s| time_ns < s.time_ns) { self.seed = None; return TapRelease::empty(); }
        TapRelease { hit: None, seed: Some(TapSeed { key: p.key, device: p.device, first: p.down_pos, time_ns, count: p.next_count }), drop_seed_on_reject: false }
    }

    pub fn commit_release(&mut self, release: TapRelease<K>, accept: bool) {
        if accept { if let Some(seed) = release.seed { self.seed = Some(seed); } }
        else if release.seed.is_some() || release.drop_seed_on_reject { self.seed = None; }
    }

    pub fn up(&mut self, device: TapDevice, source_id: u64, pos: [f32; 2], time_ns: u64, eligible: bool) -> Option<TapHit>
    where K: PartialEq {
        let release = self.finish_up(device, source_id, pos, time_ns, eligible);
        let hit = release.hit;
        self.commit_release(release, true);
        hit
    }

    fn matches_seed(seed: &TapSeed<K>, key: &K, device: TapDevice, down_pos: [f32; 2], time_ns: u64, spec: TapSpec) -> bool
    where K: PartialEq {
        if seed.key != *key || seed.device != device || !Self::within_cap(seed.count, spec.max_count) || time_ns < seed.time_ns { return false; }
        let gap = time_ns - seed.time_ns;
        if gap < spec.min_gap_ns || gap > spec.max_gap_ns { return false; }
        let dist = (down_pos[0] - seed.first[0]).hypot(down_pos[1] - seed.first[1]);
        dist.is_finite() && if spec.inclusive_distance { dist <= spec.distance } else { dist < spec.distance }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    pub hold_ms: u32,
    pub double_tap_ms: u32,
    pub slop: f32,
}
impl Policy {
    pub const fn logical(scale: f32) -> Self {
        let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        Self { hold_ms: DEFAULT_HOLD_MS, double_tap_ms: DEFAULT_DOUBLE_TAP_MS, slop: DEFAULT_SLOP * s }
    }
    pub fn resolve(
        touch_slop_pt: Option<f32>,
        drag_threshold: Option<u32>,
        long_press_ms: Option<u32>,
        double_tap_ms: Option<u32>,
        scale: f32,
    ) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let slop_pt = touch_slop_pt
            .filter(|s| s.is_finite() && *s > 0.0)
            .or_else(|| drag_threshold.filter(|&d| d > 0).map(|d| d as f32))
            .unwrap_or(DEFAULT_SLOP);
        Self {
            hold_ms: long_press_ms.filter(|&ms| ms > 0).unwrap_or(DEFAULT_HOLD_MS),
            double_tap_ms: double_tap_ms.filter(|&ms| ms >= MIN_DOUBLE_TAP_MS).unwrap_or(DEFAULT_DOUBLE_TAP_MS),
            slop: slop_pt * scale,
        }
    }
    pub fn system(long_press_ms: Option<u32>, drag_threshold: Option<u32>, scale: f32) -> Self {
        Self::resolve(None, drag_threshold, long_press_ms, None, scale)
    }
    pub fn scaled(self, scale: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        Self { slop: self.slop * scale, ..self }
    }
    pub const fn hold_ns(self) -> u64 { self.hold_ms as u64 * 1_000_000 }
    pub const fn double_tap_ns(self) -> u64 { self.double_tap_ms as u64 * 1_000_000 }
    pub fn moved_past(self, origin: [f32; 2], position: [f32; 2]) -> bool { Axis::motion(origin, position, self.slop).is_some() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent { Tap(u8), Drag(Axis), Transform, Hold, QuickPinch { outward: bool }, Scrub }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlMotion { Eligible, Left, Drag(Axis), Suppressed }

#[derive(Clone, Copy)]
enum SampleGate { Free(bool), Control(ControlMotion) }

#[derive(Clone, Copy, Debug)]
struct TransformAccum {
    pan: [f64; 2],
    zoom: f64,
    rotation: f64,
}
impl Default for TransformAccum {
    fn default() -> Self { Self { pan: [0.0; 2], zoom: 1.0, rotation: 0.0 } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joinable { Nothing, Transform, AnyChord }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Disposition { #[default] Pending, Accepted(Intent), Rejected }

#[derive(Clone, Debug, Default)]
struct Chord {
    first_ns: u64,
    last_ns: u64,
    last_down_ns: u64,
    first_up_ns: Option<u64>,
    peak: usize,
    moved: bool,
    tap_moved: bool,
    disposition: Disposition,
    hold_ns: Option<u64>,
    pair_origin: Option<[[f32; 2]; 2]>,
    pair_at_lift: Option<PairMotion>,
    pair_broken: bool,
    post_lift_origin: Option<[f32; 2]>,
    scrub: Option<TouchScrub>,
    accum: TransformAccum,
}

impl Chord {
    fn timely(&self) -> bool { self.peak == 1 || self.joins_in_time(self.last_down_ns) }
    fn joins_in_time(&self, down_ns: u64) -> bool { self.first_ns != 0 && down_ns.saturating_sub(self.first_ns) <= CHORD_NS }
}

#[derive(Clone, Copy, Debug)]
struct Track { id: u64, origin: [f32; 2], position: [f32; 2], time_ns: u64 }

fn positions<const N: usize>(tracks: &[Track]) -> Option<[[f32; 2]; N]> {
    let group: &[Track; N] = tracks.try_into().ok()?;
    Some(group.map(|track| track.position))
}

#[derive(Clone, Debug)]
pub struct Contacts {
    scope: u64,
    points: Vec<Track>,
    chord: Chord,
    transform: Option<Transform>,
    completed_pair: Option<PairMotion>,
}
impl Default for Contacts {
    fn default() -> Self {
        Self { scope: 0, points: Vec::with_capacity(10), chord: Chord::default(), transform: None, completed_pair: None }
    }
}
impl Contacts {
    pub fn transform(&self) -> Option<Transform> { self.transform }
    pub fn pair_motion(&self) -> Option<PairMotion> {
        Some(PairMotion { origins: self.chord.pair_origin?, current: positions(&self.points)? })
    }
    pub fn clear(&mut self) {
        self.points.clear();
        self.chord = Chord::default();
        self.transform = None;
        self.completed_pair = None;
    }
    pub fn scope(&self) -> u64 { self.scope }
    pub fn in_scope(&mut self, scope: u64, phase: Phase) -> bool {
        if !self.active() && phase == Phase::Down { self.scope = scope; }
        if self.scope == scope { return true; }
        if phase == Phase::Down { self.cancel(); }
        false
    }
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ { self.points.iter().map(|p| p.id) }
    pub fn only(&self, id: u64) -> bool { matches!(self.points.as_slice(), [p] if p.id == id) }
    pub fn active(&self) -> bool { !self.points.is_empty() }
    pub fn repeat_fingers(&self) -> usize { self.points.len() }
    pub fn moved(&self) -> bool { self.chord.moved }
    pub fn peak(&self) -> usize { self.chord.peak }
    pub fn contact_position(&self, id: u64) -> Option<[f32; 2]> { self.points.iter().find(|p| p.id == id).map(|p| p.position) }
    pub fn contact_origin(&self, id: u64) -> Option<[f32; 2]> { self.points.iter().find(|p| p.id == id).map(|p| p.origin) }
    pub fn rebase_origin(&mut self, id: u64, pos: [f32; 2]) {
        if let Some(track) = self.points.iter_mut().find(|p| p.id == id) {
            track.origin = pos;
            track.position = pos;
        }
        self.chord.moved = false;
    }
    pub fn cancel(&mut self) {
        self.chord.disposition = Disposition::Rejected;
        self.transform = None;
        self.chord.hold_ns = None;
        self.chord.scrub = None;
        self.chord.pair_at_lift = None;
        self.chord.pair_broken = true;
        self.chord.post_lift_origin = None;
        self.chord.accum = TransformAccum::default();
        self.completed_pair = None;
    }
    pub fn stationary(&self) -> bool {
        self.chord.peak != 0 && !self.chord.moved && self.chord.disposition != Disposition::Rejected
    }
    pub fn decided(&self) -> Option<Intent> {
        if let Disposition::Accepted(intent) = self.chord.disposition { Some(intent) } else { None }
    }
    pub fn suspends_navigation(&self) -> bool {
        self.repeat_fingers() >= 3 || (self.active() && matches!(self.decided(), Some(Intent::Hold | Intent::Scrub)))
    }
    pub fn single_hold_contact(&self) -> Option<(u64, [f32; 2])> {
        let [track] = self.points.as_slice() else { return None };
        (self.chord.first_ns != 0 && self.chord.peak == 1 && self.chord.hold_ns.is_some())
            .then_some((track.id, track.position))
    }
    pub fn repeat_pending(&self) -> bool { self.chord.hold_ns.is_some() }
    pub fn joinable_at(&self, time_ns: u64) -> Joinable {
        let chord = &self.chord;
        if !self.active() || chord.moved || chord.first_up_ns.is_some() || chord.disposition != Disposition::Pending { return Joinable::Nothing; }
        if chord.joins_in_time(time_ns) { Joinable::AnyChord } else { Joinable::Transform }
    }
    pub fn decline_single_hold(&mut self, id: u64) {
        if self.only(id) { self.decline_hold(); }
    }
    pub fn decline_hold(&mut self) { self.chord.hold_ns = None; }
    pub fn repeat_deadline(&self) -> Option<u64> { self.chord.hold_ns }
    pub fn advance(&mut self, now_ns: u64) -> Option<Intent> {
        if now_ns < self.chord.hold_ns? { return None; }
        self.chord.hold_ns = (self.points.len() > 1).then(|| now_ns.saturating_add(80_000_000));
        self.chord.scrub = None;
        self.chord.disposition = Disposition::Accepted(Intent::Hold);
        Some(Intent::Hold)
    }
    pub fn released_pair(&self) -> Option<PairMotion> {
        (self.chord.last_ns.saturating_sub(self.chord.first_up_ns?) <= CHORD_NS).then_some(self.completed_pair?)
    }
    pub fn contact(&mut self, id: u64, phase: Phase, pos: Option<[f32; 2]>, time_ns: u64, policy: Policy, eligible: bool) -> Option<Intent> {
        self.contact_inner(id, phase, pos, time_ns, policy, SampleGate::Free(eligible))
    }
    pub fn contact_control(
        &mut self, id: u64, phase: Phase, pos: Option<[f32; 2]>, time_ns: u64, policy: Policy, control: ControlMotion,
    ) -> Option<Intent> {
        self.contact_inner(id, phase, pos, time_ns, policy, SampleGate::Control(control))
    }
    fn contact_inner(
        &mut self, id: u64, phase: Phase, pos: Option<[f32; 2]>, time_ns: u64, policy: Policy, gate: SampleGate,
    ) -> Option<Intent> {
        let (eligible, control) = match gate {
            SampleGate::Free(eligible) => (eligible, None),
            SampleGate::Control(ctrl) => (ctrl != ControlMotion::Suppressed, Some(ctrl)),
        };
        self.transform = None;
        self.completed_pair = None;
        let pos = pos.filter(|p| p.iter().all(|v| v.is_finite()));
        if phase == Phase::Down {
            self.down(id, pos?, time_ns, policy, eligible);
            return None;
        }
        let index = self.points.iter().position(|p| p.id == id)?;
        if phase == Phase::Cancel {
            self.points.remove(index);
            self.chord.accum = TransformAccum::default();
            self.chord.hold_ns = None;
            self.chord.scrub = None;
            self.chord.pair_at_lift = None;
            self.chord.pair_broken = true;
            self.chord.post_lift_origin = None;
            if eligible && matches!(self.decided(), Some(Intent::Drag(_) | Intent::Transform)) {
                self.chord.first_up_ns = Some(self.chord.first_up_ns.map_or(time_ns, |ns| ns.min(time_ns)));
            } else { self.cancel(); }
            return None;
        }
        let track = &mut self.points[index];
        let pos = match (pos, phase) { (Some(p), _) => p, (None, Phase::Up) => track.position, _ => return None };
        let origin = track.origin;
        let previous = std::mem::replace(&mut track.position, pos);
        let backwards = time_ns < std::mem::replace(&mut track.time_ns, time_ns);
        if !eligible || backwards { self.cancel(); }
        self.chord.last_ns = self.chord.last_ns.max(time_ns);
        let control = control.filter(|_| self.points.len() == 1 && self.chord.peak == 1);
        let axis = match control {
            Some(_) if self.chord.disposition == Disposition::Accepted(Intent::Hold) => {
                self.chord.moved |= Axis::motion(origin, pos, policy.slop).is_some();
                None
            }
            Some(ControlMotion::Eligible) => None,
            Some(ControlMotion::Left | ControlMotion::Suppressed) => { (self.chord.moved, self.chord.tap_moved) = (true, true); None }
            Some(ControlMotion::Drag(axis)) => { (self.chord.moved, self.chord.tap_moved) = (true, true); Some(axis) }
            None => {
                let axis = Axis::motion(origin, pos, policy.slop);
                self.chord.moved |= axis.is_some();
                let limit = if self.chord.peak > 1 { self.chord.peak as f32 * policy.slop } else { policy.slop };
                let dist = (pos[0] - origin[0]).hypot(pos[1] - origin[1]);
                self.chord.tap_moved |= !dist.is_finite() || dist >= limit;
                axis
            }
        };
        if self.chord.moved { self.chord.hold_ns = None; }
        if phase == Phase::Up { return self.up(index, pos, time_ns, policy, control.is_some()); }
        if matches!(self.chord.disposition, Disposition::Rejected | Disposition::Accepted(Intent::Hold | Intent::Scrub)) { return None; }
        if self.points.len() == 3 && self.chord.scrub.is_some() {
            if self.chord.last_ns.saturating_sub(self.chord.first_ns) > SCRUB_WINDOW_NS {
                self.chord.scrub = None;
            } else if self.chord.scrub.as_mut().is_some_and(|scrub| scrub.update(positions(&self.points).unwrap(), policy.slop)) {
                self.chord.disposition = Disposition::Accepted(Intent::Scrub);
                self.chord.scrub = None;
                self.chord.hold_ns = None;
                self.chord.pair_at_lift = None;
                self.chord.pair_broken = true;
                return Some(Intent::Scrub);
            }
        }
        if self.points.len() >= 2 {
            let pairs = self.points.iter().enumerate().map(|(i, t)| (if i == index { previous } else { t.position }, t.position));
            let step = motion::reduce_transform(pairs)?;
            if self.chord.disposition == Disposition::Accepted(Intent::Transform) {
                if step.transform.is_non_identity() { self.transform = Some(step.transform); }
                return None;
            }
            self.chord.accum.pan[0] += step.pan[0];
            self.chord.accum.pan[1] += step.pan[1];
            self.chord.accum.zoom *= step.scale;
            self.chord.accum.rotation += step.rotation;
            let slop = f64::from(policy.slop);
            let pan_motion = self.chord.accum.pan[0].hypot(self.chord.accum.pan[1]);
            let zoom_motion = (1.0 - self.chord.accum.zoom).abs() * step.prev_radius;
            let rotation_motion = self.chord.accum.rotation.abs() * step.prev_radius;
            if pan_motion > slop || zoom_motion > slop || rotation_motion > slop {
                self.chord.disposition = Disposition::Accepted(Intent::Transform);
                self.chord.hold_ns = None;
                if step.transform.is_non_identity() { self.transform = Some(step.transform); }
                return Some(Intent::Transform);
            }
            return None;
        }
        if self.chord.first_up_ns.is_some()
            && let Some(lift_origin) = self.chord.post_lift_origin
            && !within_tap_slop(lift_origin, pos, policy.slop)
        {
            self.chord.pair_at_lift = None;
            self.chord.pair_broken = true;
        }
        match self.chord.disposition {
            Disposition::Accepted(Intent::Transform | Intent::Drag(_)) => {
                if control.is_some() && axis.is_none() { return None; }
                if pos != previous {
                    self.transform = Some(Transform { from: previous, to: pos, scale: 1., rotation: 0. });
                }
                None
            }
            Disposition::Pending if self.chord.peak == 1 => {
                let axis = axis?;
                self.transform = Some(Transform { from: origin, to: pos, scale: 1., rotation: 0. });
                self.chord.disposition = Disposition::Accepted(Intent::Drag(axis));
                Some(Intent::Drag(axis))
            }
            _ => None,
        }
    }
    fn down(&mut self, id: u64, pos: [f32; 2], time_ns: u64, policy: Policy, eligible: bool) {
        if !self.active() { self.chord = Chord { first_ns: time_ns, ..Chord::default() }; }
        let existing = self.points.iter().position(|p| p.id == id);
        let track = Track { id, origin: pos, position: pos, time_ns };
        match existing { Some(index) => self.points[index] = track, None => self.points.push(track) }
        let count = self.points.len();
        let chord = &mut self.chord;
        chord.peak = chord.peak.max(count);
        chord.first_ns = chord.first_ns.min(time_ns);
        chord.last_down_ns = chord.last_down_ns.max(time_ns);
        chord.last_ns = chord.last_ns.max(time_ns);
        chord.accum = TransformAccum::default();
        chord.post_lift_origin = None;
        if count > 2 || chord.first_up_ns.is_some() {
            chord.pair_at_lift = None;
            chord.pair_broken = true;
        }
        if !eligible || existing.is_some() || (chord.first_up_ns.is_some() && chord.disposition == Disposition::Pending) {
            chord.disposition = Disposition::Rejected;
        }
        let pending = chord.disposition == Disposition::Pending && !chord.moved && chord.timely();
        chord.hold_ns = (pending && count <= 3).then(|| chord.last_down_ns.saturating_add(policy.hold_ns()));
        chord.pair_origin = (!chord.pair_broken && chord.peak <= 2).then(|| positions(&self.points)).flatten();
        chord.scrub = (pending && chord.peak == 3 && chord.first_up_ns.is_none()).then(|| positions(&self.points)).flatten().map(TouchScrub::new);
    }
    fn up(&mut self, index: usize, pos: [f32; 2], time_ns: u64, policy: Policy, control_tap: bool) -> Option<Intent> {
        if self.chord.first_up_ns.is_none() && !self.chord.pair_broken { self.chord.pair_at_lift = self.pair_motion(); }
        self.points.remove(index);
        let chord = &mut self.chord;
        chord.accum = TransformAccum::default();
        let first_up = chord.first_up_ns.map_or(time_ns, |ns| ns.min(time_ns));
        chord.first_up_ns = Some(first_up);
        chord.hold_ns = None;
        chord.scrub = None;
        if self.points.len() == 1 && chord.post_lift_origin.is_none() {
            chord.post_lift_origin = Some(self.points[0].position);
        } else if self.points.is_empty()
            && let Some(lift_origin) = chord.post_lift_origin.take()
            && !within_tap_slop(lift_origin, pos, policy.slop)
        {
            chord.pair_at_lift = None;
            chord.pair_broken = true;
        }
        if !self.points.is_empty() || !chord.timely() || !matches!(chord.disposition, Disposition::Pending | Disposition::Accepted(Intent::Transform)) {
            return None;
        }
        if chord.peak == 2 && !chord.pair_broken {
            self.completed_pair = chord.pair_at_lift;
            if first_up.saturating_sub(chord.last_down_ns) <= 300_000_000 && chord.last_ns.saturating_sub(first_up) <= 100_000_000
                && let Some(outward) = self.completed_pair.and_then(|pair| pair.quick_pinch(policy.slop)) {
                return Some(Intent::QuickPinch { outward });
            }
        }
        let within_time = control_tap || chord.last_ns.saturating_sub(chord.first_ns) <= CHORD_NS;
        (chord.disposition == Disposition::Pending && !chord.tap_moved && (1..=4).contains(&chord.peak) && within_time)
            .then_some(Intent::Tap(chord.peak as u8))
    }
}

#[derive(Clone, Debug)]
struct TouchScrub {
    origins: [[f32; 2]; 3],
    axis: Option<[f32; 2]>,
    extremes: [f32; 3],
    legs: u8,
    failed: bool,
}
impl TouchScrub {
    fn new(origins: [[f32; 2]; 3]) -> Self {
        Self { origins, axis: None, extremes: [0.; 3], legs: 0, failed: false }
    }

    fn update(&mut self, positions: [[f32; 2]; 3], slop: f32) -> bool {
        if self.failed { return false; }
        let leg = slop * SCRUB_LEG_SLOP_SCALE;
        let transverse = slop * SCRUB_TRANSVERSE_SLOP_SCALE;
        let offsets: [[f32; 2]; 3] = std::array::from_fn(|i| [positions[i][0] - self.origins[i][0], positions[i][1] - self.origins[i][1]]);
        let axis = if let Some(axis) = self.axis { axis } else {
            let center = offsets.iter().fold([0.; 2], |sum, p| [sum[0] + p[0] / 3., sum[1] + p[1] / 3.]);
            let length = center[0].hypot(center[1]);
            if length < leg { return false; }
            [center[0] / length, center[1] / length]
        };
        if offsets.iter().any(|p| (p[0] * axis[1] - p[1] * axis[0]).abs() > transverse) {
            self.failed = true;
            return false;
        }
        let projected = offsets.map(|p| p[0] * axis[0] + p[1] * axis[1]);
        if self.legs == 0 {
            if projected.iter().all(|p| *p >= leg) {
                self.axis = Some(axis);
                self.extremes = projected;
                self.legs = 1;
            }
        } else {
            let direction = if self.legs == 1 { 1. } else { -1. };
            for (extreme, current) in self.extremes.iter_mut().zip(projected) {
                if (current - *extreme) * direction > 0. { *extreme = current; }
            }
            if projected.iter().zip(self.extremes).all(|(current, extreme)| (extreme - current) * direction >= leg) {
                self.extremes = projected;
                self.legs += 1;
            }
        }
        self.legs == 3
    }
}

#[cfg(test)]
mod tests;
