//! Device-time recognition for a single contact scope.

mod clock;
mod edge;
mod motion;
pub mod surfaces;
pub use clock::DeviceMillisClock;
pub use edge::{
    EDGE_GRAB_CATCH_UP_MS, EDGE_GRAB_DISTANCE, EDGE_REACH, EdgeAxes, EdgeGrab, EdgeGrabProgress, EdgeMotion, EdgeReach,
    SCROLLING_EDGE_REACH, edge_claim, inward_edge_reach,
};
pub use motion::{
    Axis, PairMotion, QUICK_PINCH_IN_MAX, QUICK_PINCH_LIFT_NS, QUICK_PINCH_MAX_NS,
    QUICK_PINCH_MAX_SIN_TURN, QUICK_PINCH_OUT_MIN, ScaleQuickPinch, Transform,
};
pub use surfaces::{
    CanvasSurfacePlan, DismissPhase, PopupDecision, PopupPressState, SteerKey, SteerKeys, SteerTarget, SurfaceDecision,
    SurfaceEntry, SurfaceId, SurfaceOwner, SurfacePreset, SurfacePress, SurfacePressTarget, decide_ordinary_surfaces,
    decide_popups, decide_surfaces, merge_surface_ids, resolve_close_ids,
};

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
pub const THIRD_FINGER_WITHDRAW_MS: u32 = 200;
pub const THIRD_FINGER_WITHDRAW_NS: u64 = THIRD_FINGER_WITHDRAW_MS as u64 * 1_000_000;
pub const DEFAULT_DOUBLE_CLICK_NS: u64 = 350_000_000;
const SCRUB_WINDOW_NS: u64 = 2_000_000_000;
const SCRUB_LEG_SLOP_SCALE: f32 = 2.0;
const SETTLING_TRAVEL_SLOPS: f32 = 2.0;
const SCRUB_TRANSVERSE_SLOP_SCALE: f32 = 3.0;
const SCRUB_TRANSVERSE_PER_TRAVEL: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TapDevice { Mouse, Pen, Touch }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapClock { DownToDown, UpToDown, UpToUp, UpToDownOnRelease }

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
    pub max_hold_ns: u64,
    pub distance: f32,
    pub inclusive_distance: bool,
    pub axis: Option<Axis>,
    pub slop: TapSlop,
    pub max_count: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapHit { pub count: u8, pub first: [f32; 2], pub down: [f32; 2] }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondTap { pub at: [f32; 2], pub reach: f32, pub within_ns: u64 }

#[derive(Clone, Debug)]
struct TapSeed<K> { key: K, device: TapDevice, first: [f32; 2], time_ns: u64, count: u8 }

#[derive(Clone, Debug)]
struct PendingTap<K> {
    key: K, device: TapDevice, source_id: u64, down_pos: [f32; 2], down_ns: u64, last_ns: u64, max_dist: f32, moved: bool, next_count: u8, spec: TapSpec,
}

#[derive(Clone, Debug)]
pub struct TapRelease<K> { pub hit: Option<TapHit>, pub second_tap: Option<SecondTap>, seed: Option<TapSeed<K>>, drop_seed_on_reject: bool }

impl<K> TapRelease<K> {
    const fn empty() -> Self { Self { hit: None, second_tap: None, seed: None, drop_seed_on_reject: false } }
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
        PendingTap { key, device, source_id, down_pos: pos, down_ns: time_ns, last_ns: time_ns, max_dist: 0.0, moved: false, next_count, spec }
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
        if matches!(spec.clock, TapClock::UpToUp | TapClock::UpToDownOnRelease) {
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
        let held = time_ns.saturating_sub(p.down_ns) >= p.spec.max_hold_ns;
        if !eligible || p.moved || held || !pos[0].is_finite() || !pos[1].is_finite() || time_ns < p.last_ns || !p.spec.slop.allows_dist(dist) {
            self.seed = None;
            return TapRelease::empty();
        }
        if p.spec.clock == TapClock::DownToDown { return TapRelease { drop_seed_on_reject: true, ..TapRelease::empty() }; }
        if matches!(p.spec.clock, TapClock::UpToUp | TapClock::UpToDownOnRelease) {
            let match_ns = if p.spec.clock == TapClock::UpToUp { time_ns } else { p.down_ns };
            if let Some(seed) = self.seed.as_ref().filter(|s| Self::matches_seed(s, &p.key, p.device, p.down_pos, match_ns, p.spec)) {
                let hit = TapHit { count: seed.count.saturating_add(1), first: seed.first, down: p.down_pos };
                self.seed = None;
                return TapRelease { hit: Some(hit), ..TapRelease::empty() };
            }
        }
        if self.seed.as_ref().is_some_and(|s| time_ns < s.time_ns) { self.seed = None; return TapRelease::empty(); }
        let second_tap = Self::within_cap(p.next_count, p.spec.max_count)
            .then_some(SecondTap { at: p.down_pos, reach: p.spec.distance, within_ns: p.spec.max_gap_ns });
        TapRelease { hit: None, second_tap, seed: Some(TapSeed { key: p.key, device: p.device, first: p.down_pos, time_ns, count: p.next_count }), drop_seed_on_reject: false }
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
        let apart = [down_pos[0] - seed.first[0], down_pos[1] - seed.first[1]];
        let dist = spec.axis.map_or_else(|| apart[0].hypot(apart[1]), |axis| axis.along(apart).abs());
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
pub enum SingleHold { Still, Settling }
impl SingleHold {
    pub const fn duration_ns(self, policy: Policy) -> u64 {
        match self { Self::Still => policy.hold_ns(), Self::Settling => policy.hold_ns() / 4 * 3 }
    }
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
impl TransformAccum {
    fn ending_at(self, to: [f32; 2]) -> Transform {
        let from = [0, 1].map(|axis| (f64::from(to[axis]) - self.pan[axis]) as f32);
        Transform { from, to, scale: self.zoom as f32, rotation: self.rotation as f32 }
    }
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
    tap_travel: f32,
    disposition: Disposition,
    hold_ns: Option<u64>,
    hold_anchor: [f32; 2],
    pair_origin: Option<[[f32; 2]; 2]>,
    pair_at_lift: Option<PairMotion>,
    pair_broken: bool,
    scrub: Option<TouchScrub>,
    accum: TransformAccum,
}

impl Chord {
    fn timely(&self) -> bool { self.peak == 1 || self.joins_in_time(self.last_down_ns) }
    fn open(&self) -> bool {
        self.timely() && match self.disposition {
            Disposition::Pending => true,
            Disposition::Accepted(Intent::Transform | Intent::Drag(_)) => self.peak == 2,
            _ => false,
        }
    }
    fn three_finger_gesture(&self) -> bool {
        self.peak >= 3 && !matches!(self.disposition, Disposition::Accepted(Intent::Transform | Intent::Drag(_)))
    }
    fn within_tap_travel(&self, slop: f32) -> bool { self.tap_travel < self.peak as f32 * slop }
    fn leaving_tap(&self, time_ns: u64, slop: f32) -> Option<LeavingTap> {
        (self.first_up_ns.is_some() && (2..=4).contains(&self.peak) && self.open() && self.within_tap_travel(slop) && self.joins_in_time(time_ns))
            .then_some(LeavingTap { first_ns: self.first_ns, fingers: self.peak, travel: self.tap_travel })
    }
    fn arm_hold(&mut self, fingers: usize, policy: Policy, single: SingleHold, anchor: [f32; 2]) {
        let pending = self.disposition == Disposition::Pending && !self.moved && self.timely();
        self.hold_anchor = anchor;
        self.hold_ns = (pending && (1..=3).contains(&fingers)).then(|| {
            let duration = if fingers == 1 { single.duration_ns(policy) } else { policy.hold_ns() };
            self.last_down_ns.saturating_add(duration)
        });
    }
    fn joins_in_time(&self, down_ns: u64) -> bool {
        self.first_ns != 0 && down_ns != 0 && down_ns.saturating_sub(self.first_ns) <= CHORD_NS
    }
}

#[derive(Clone, Copy, Debug)]
struct Track { id: u64, origin: [f32; 2], position: [f32; 2], time_ns: u64, leaving: bool }

#[derive(Clone, Copy, Debug)]
struct LeavingTap { first_ns: u64, fingers: usize, travel: f32 }

#[derive(Clone, Debug)]
pub struct Contacts {
    scope: u64,
    single_hold: SingleHold,
    points: Vec<Track>,
    chord: Chord,
    leaving: Option<LeavingTap>,
    transform: Option<Transform>,
    completed_pair: Option<PairMotion>,
    withdrawn: bool,
}
impl Default for Contacts {
    fn default() -> Self {
        Self::with_single_hold(SingleHold::Still)
    }
}
impl Contacts {
    pub fn with_single_hold(single_hold: SingleHold) -> Self {
        Self { scope: 0, single_hold, points: Vec::with_capacity(10), chord: Chord::default(), leaving: None, transform: None, completed_pair: None, withdrawn: false }
    }
    pub fn transform(&self) -> Option<Transform> { self.transform }
    pub fn motion_withdrawn(&self) -> bool { self.withdrawn }
    fn driving_indices(&self) -> Option<[usize; 2]> {
        let mut drivers = self.points.iter().enumerate().filter_map(|(i, p)| (!p.leaving).then_some(i));
        Some([drivers.next()?, drivers.next()?])
    }
    pub fn drives(&self, id: u64) -> bool {
        self.points.iter().filter(|p| !p.leaving).take(2).any(|p| p.id == id)
    }
    pub fn pair_motion(&self) -> Option<PairMotion> {
        let [a, b] = self.driving_indices()?;
        Some(PairMotion { origins: self.chord.pair_origin?, current: [self.points[a].position, self.points[b].position] })
    }
    pub fn clear(&mut self) {
        self.points.clear();
        self.chord = Chord::default();
        self.leaving = None;
        self.transform = None;
        self.completed_pair = None;
        self.withdrawn = false;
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
    pub fn lifting(&self) -> bool { self.active() && self.chord.first_up_ns.is_some() }
    pub fn first_down_ns(&self) -> u64 { self.chord.first_ns }
    pub fn contact_position(&self, id: u64) -> Option<[f32; 2]> { self.points.iter().find(|p| p.id == id).map(|p| p.position) }
    pub fn contact_origin(&self, id: u64) -> Option<[f32; 2]> { self.points.iter().find(|p| p.id == id).map(|p| p.origin) }
    pub fn rebase_origin(&mut self, id: u64, pos: [f32; 2]) {
        if let Some(track) = self.points.iter_mut().find(|p| p.id == id) {
            track.origin = pos;
            track.position = pos;
        }
        self.chord.moved = false;
        self.chord.hold_anchor = pos;
    }
    pub fn cancel(&mut self) {
        self.chord.disposition = Disposition::Rejected;
        self.leaving = None;
        self.transform = None;
        self.chord.hold_ns = None;
        self.chord.scrub = None;
        self.chord.pair_at_lift = None;
        self.chord.pair_broken = true;
        self.chord.accum = TransformAccum::default();
        self.completed_pair = None;
        self.withdrawn = false;
    }
    pub fn stationary(&self) -> bool {
        self.chord.peak != 0 && !self.chord.moved && self.chord.disposition != Disposition::Rejected
    }
    pub fn decided(&self) -> Option<Intent> {
        if let Disposition::Accepted(intent) = self.chord.disposition { Some(intent) } else { None }
    }
    pub fn suspends_navigation(&self) -> bool {
        self.active() && (self.chord.three_finger_gesture() || matches!(self.decided(), Some(Intent::Hold | Intent::Scrub)))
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
        self.withdrawn = false;
        let pos = pos.filter(|p| p.iter().all(|v| v.is_finite()));
        if phase == Phase::Down {
            self.down(id, pos?, time_ns, policy, eligible);
            return None;
        }
        let index = self.points.iter().position(|p| p.id == id)?;
        if phase == Phase::Cancel {
            self.points.remove(index);
            self.leaving = None;
            self.chord.accum = TransformAccum::default();
            self.chord.hold_ns = None;
            self.chord.scrub = None;
            self.chord.pair_at_lift = None;
            self.chord.pair_broken = true;
            if eligible && matches!(self.decided(), Some(Intent::Drag(_) | Intent::Transform)) {
                self.chord.first_up_ns = Some(self.chord.first_up_ns.map_or(time_ns, |ns| ns.min(time_ns)));
            } else { self.cancel(); }
            return None;
        }
        let track = &mut self.points[index];
        let pos = match (pos, phase) { (Some(p), _) => p, (None, Phase::Up) => track.position, _ => return None };
        let (origin, leaving) = (track.origin, track.leaving);
        let previous = std::mem::replace(&mut track.position, pos);
        let backwards = time_ns < std::mem::replace(&mut track.time_ns, time_ns);
        if !eligible || backwards { self.cancel(); }
        self.chord.last_ns = self.chord.last_ns.max(time_ns);
        let control = control.filter(|_| self.points.len() == 1 && self.chord.peak == 1);
        let mut single_travel = None;
        let axis = match control {
            Some(_) if self.chord.disposition == Disposition::Accepted(Intent::Hold) => {
                self.chord.moved |= Axis::motion(origin, pos, policy.slop).is_some();
                None
            }
            Some(ControlMotion::Eligible) => None,
            Some(ControlMotion::Left | ControlMotion::Suppressed) => { (self.chord.moved, self.chord.tap_travel) = (true, f32::INFINITY); None }
            Some(ControlMotion::Drag(axis)) => { (self.chord.moved, self.chord.tap_travel) = (true, f32::INFINITY); Some(axis) }
            None => {
                let travel = (pos[0] - origin[0]).hypot(pos[1] - origin[1]);
                if leaving {
                    if let Some(tap) = &mut self.leaving { tap.travel = tap.travel.max(travel); }
                    None
                } else {
                    let axis = Axis::motion(origin, pos, policy.slop);
                    self.chord.moved |= axis.is_some();
                    self.chord.tap_travel = self.chord.tap_travel.max(travel);
                    if self.points.len() == 1 && self.chord.peak == 1 { single_travel = Some(travel); }
                    axis
                }
            }
        };
        if let Some(travel) = single_travel.filter(|_| self.single_hold == SingleHold::Settling) {
            if travel > policy.slop * SETTLING_TRAVEL_SLOPS {
                self.chord.hold_ns = None;
            } else if self.chord.hold_ns.is_some() && policy.moved_past(self.chord.hold_anchor, pos) {
                self.chord.hold_anchor = pos;
                self.chord.hold_ns = Some(time_ns.saturating_add(self.single_hold.duration_ns(policy)));
            }
        } else if self.chord.moved {
            self.chord.hold_ns = None;
        }
        if phase == Phase::Up { return self.up(index, time_ns, policy, control.is_some()); }
        if let Some(tap) = self.leaving
            && (tap.travel >= tap.fingers as f32 * policy.slop
                || !self.chord.within_tap_travel(policy.slop)
                || time_ns.saturating_sub(tap.first_ns) > CHORD_NS)
        {
            self.leaving = None;
            for point in &mut self.points { point.leaving = false; }
            self.chord.peak = self.chord.peak.max(self.points.len());
            self.chord.tap_travel = f32::INFINITY;
            self.chord.pair_broken = true;
            self.chord.pair_origin = None;
            self.chord.scrub = None;
            self.chord.hold_ns = None;
        }
        if matches!(self.chord.disposition, Disposition::Rejected | Disposition::Accepted(Intent::Hold | Intent::Scrub)) { return None; }
        if let Some(scrub) = &mut self.chord.scrub {
            if self.chord.last_ns.saturating_sub(self.chord.first_ns) > SCRUB_WINDOW_NS {
                self.chord.scrub = None;
            } else if scrub.update(&self.points, policy.slop) {
                self.chord.disposition = Disposition::Accepted(Intent::Scrub);
                self.chord.scrub = None;
                self.chord.hold_ns = None;
                self.chord.pair_at_lift = None;
                self.chord.pair_broken = true;
                return Some(Intent::Scrub);
            }
        }
        if let Some([a, b]) = self.driving_indices() {
            if self.chord.three_finger_gesture() || (index != a && index != b) { return None; }
            let step = motion::reduce_transform([
                (if a == index { previous } else { self.points[a].position }, self.points[a].position),
                (if b == index { previous } else { self.points[b].position }, self.points[b].position),
            ])?;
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
                self.transform = Some(self.chord.accum.ending_at(step.transform.to));
                return Some(Intent::Transform);
            }
            return None;
        }
        if self.points[index].leaving { return None; }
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
    fn withdraws_for_third_finger(&self, time_ns: u64, policy: Policy) -> bool {
        if self.chord.peak >= 3
            || !matches!(self.chord.disposition, Disposition::Accepted(Intent::Transform | Intent::Drag(_)))
            || self.chord.first_up_ns.is_some()
            || self.leaving.is_some()
            || !self.chord.joins_in_time(time_ns)
            || time_ns.saturating_sub(self.chord.last_down_ns) > THIRD_FINGER_WITHDRAW_NS
        {
            return false;
        }
        let Some([a, b]) = self.driving_indices() else { return false };
        let (a, b) = (self.points[a], self.points[b]);
        !motion::opposing_motion(a.origin, a.position, b.origin, b.position, policy.slop)
    }
    fn down(&mut self, id: u64, pos: [f32; 2], time_ns: u64, policy: Policy, eligible: bool) {
        let existing = self.points.iter().position(|p| p.id == id);
        if !self.active() {
            (self.chord, self.leaving) = (Chord { first_ns: time_ns, ..Chord::default() }, None);
        } else if eligible && existing.is_none() && self.leaving.is_none() && let Some(tap) = self.chord.leaving_tap(time_ns, policy.slop) {
            (self.chord, self.leaving) = (Chord { first_ns: time_ns, ..Chord::default() }, Some(tap));
            for point in &mut self.points { point.leaving = true; }
        }
        let withdraw = eligible && existing.is_none() && self.withdraws_for_third_finger(time_ns, policy);
        let track = Track { id, origin: pos, position: pos, time_ns, leaving: false };
        match existing { Some(index) => self.points[index] = track, None => self.points.push(track) }
        let count = self.points.iter().filter(|point| !point.leaving).count();
        if withdraw {
            self.withdrawn = true;
            self.chord.disposition = Disposition::Pending;
        }
        let chord = &mut self.chord;
        chord.peak = chord.peak.max(count);
        chord.first_ns = chord.first_ns.min(time_ns);
        chord.last_down_ns = chord.last_down_ns.max(time_ns);
        chord.last_ns = chord.last_ns.max(time_ns);
        chord.accum = TransformAccum::default();
        if count > 2 || chord.first_up_ns.is_some() {
            chord.pair_at_lift = None;
            chord.pair_broken = true;
        }
        if !eligible || existing.is_some() || (chord.first_up_ns.is_some() && chord.disposition == Disposition::Pending) {
            chord.disposition = Disposition::Rejected;
        }
        if self.leaving.is_none() { chord.arm_hold(count, policy, self.single_hold, pos); }
        let pair = (!chord.pair_broken && chord.peak <= 2 && self.leaving.is_none())
            .then(|| self.driving_indices().map(|[a, b]| [self.points[a].position, self.points[b].position]))
            .flatten();
        if let Some(pair) = pair {
            self.chord.pair_origin = Some(pair);
        } else if self.chord.disposition != Disposition::Accepted(Intent::Transform) {
            self.chord.pair_origin = None;
        }
        let arm_scrub = self.chord.open() && (3..=4).contains(&count) && self.chord.first_up_ns.is_none() && self.leaving.is_none();
        self.chord.scrub = arm_scrub.then(|| TouchScrub::armed(&self.points));
    }
    fn leave(&mut self, index: usize, time_ns: u64, policy: Policy) -> Option<Intent> {
        self.points.remove(index);
        self.chord.accum = TransformAccum::default();
        if self.points.iter().any(|point| point.leaving) { return None; }
        let tap = self.leaving.take()?;
        let anchor = self.points.first().map_or([0.0; 2], |p| p.position);
        self.chord.arm_hold(self.points.len(), policy, self.single_hold, anchor);
        (self.chord.within_tap_travel(policy.slop) && tap.travel < tap.fingers as f32 * policy.slop && time_ns.saturating_sub(tap.first_ns) <= CHORD_NS)
            .then_some(Intent::Tap(tap.fingers as u8))
    }
    fn up(&mut self, index: usize, time_ns: u64, policy: Policy, control_tap: bool) -> Option<Intent> {
        if self.points[index].leaving { return self.leave(index, time_ns, policy); }
        if self.leaving.is_some() { self.cancel(); }
        if self.chord.first_up_ns.is_none() && !self.chord.pair_broken { self.chord.pair_at_lift = self.pair_motion(); }
        self.points.remove(index);
        let chord = &mut self.chord;
        chord.accum = TransformAccum::default();
        let first_up = chord.first_up_ns.map_or(time_ns, |ns| ns.min(time_ns));
        chord.first_up_ns = Some(first_up);
        chord.hold_ns = None;
        chord.scrub = None;
        if !self.points.is_empty() || !chord.open() {
            return None;
        }
        if chord.peak == 2 && !chord.pair_broken {
            self.completed_pair = chord.pair_at_lift;
            if first_up.saturating_sub(chord.last_down_ns) <= QUICK_PINCH_MAX_NS
                && chord.last_ns.saturating_sub(first_up) <= QUICK_PINCH_LIFT_NS
                && let Some(outward) = self.completed_pair.and_then(|pair| pair.quick_pinch(policy.slop)) {
                return Some(Intent::QuickPinch { outward });
            }
        }
        let within_time = control_tap || chord.last_ns.saturating_sub(chord.first_ns) <= CHORD_NS;
        (chord.within_tap_travel(policy.slop) && (1..=4).contains(&chord.peak) && within_time)
            .then_some(Intent::Tap(chord.peak as u8))
    }
}

#[derive(Clone, Debug, Default)]
struct TouchScrub {
    origins: [[f32; 2]; 4],
    axis: Option<[f32; 2]>,
    extremes: [f32; 4],
    reach: f32,
    legs: u8,
    failed: bool,
}
impl TouchScrub {
    fn armed(fingers: &[Track]) -> Self {
        let mut origins = [[0.0; 2]; 4];
        for (origin, track) in origins.iter_mut().zip(fingers) {
            *origin = track.position;
        }
        Self { origins, ..Self::default() }
    }
    fn update(&mut self, fingers: &[Track], slop: f32) -> bool {
        if self.failed { return false; }
        let leg = slop * SCRUB_LEG_SLOP_SCALE;
        let offsets = fingers.iter().zip(self.origins).map(|(t, origin)| [t.position[0] - origin[0], t.position[1] - origin[1]]);
        let axis = if let Some(axis) = self.axis { axis } else {
            let sum = offsets.clone().fold([0.; 2], |sum, p| [sum[0] + p[0], sum[1] + p[1]]);
            let length = sum[0].hypot(sum[1]);
            if length < leg * fingers.len() as f32 { return false; }
            [sum[0] / length, sum[1] / length]
        };
        let projected = offsets.clone().map(|p| p[0] * axis[0] + p[1] * axis[1]);
        self.reach = projected.clone().fold(self.reach, |reach, p| reach.max(p.abs()));
        let transverse = (slop * SCRUB_TRANSVERSE_SLOP_SCALE).max(self.reach * SCRUB_TRANSVERSE_PER_TRAVEL);
        if offsets.map(|p| p[0] * axis[1] - p[1] * axis[0]).any(|p| p.abs() > transverse) {
            self.failed = true;
            return false;
        }
        let direction = if self.legs == 1 { 1. } else { -1. };
        let turned = if self.legs == 0 {
            projected.clone().all(|p| p >= leg)
        } else {
            for (extreme, current) in self.extremes.iter_mut().zip(projected.clone()) {
                if (current - *extreme) * direction > 0. { *extreme = current; }
            }
            projected.clone().zip(self.extremes).all(|(current, extreme)| (extreme - current) * direction >= leg)
        };
        if turned {
            self.axis = Some(axis);
            for (extreme, current) in self.extremes.iter_mut().zip(projected) { *extreme = current; }
            self.legs += 1;
        }
        self.legs == 3
    }
}

#[cfg(test)]
mod tests;
