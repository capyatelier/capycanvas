use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use ctk_scene::{Color, Radii, Rect, ShapeKind};

use crate::anim::{AnimProp, Curve, Transition};
use crate::style::{Border, FocusRing, PressStyle, Shadow, SurfaceMotion};

pub trait Lerp: Copy {
    fn lerp(self, other: Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(self, other: Self, t: f32) -> Self { self + (other - self) * t }
}

impl Lerp for Rect {
    fn lerp(self, other: Self, t: f32) -> Self {
        Rect::new(
            self.x.lerp(other.x, t),
            self.y.lerp(other.y, t),
            self.width.lerp(other.width, t),
            self.height.lerp(other.height, t),
        )
    }
}

impl Lerp for Color {
    fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Color([0, 1, 2, 3].map(|i| self.0[i].lerp(other.0[i], t)))
    }
}

impl Lerp for Border {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self { color: self.color.lerp(other.color, t), width: self.width.lerp(other.width, t) }
    }
}

impl Lerp for FocusRing {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self { color: self.color.lerp(other.color, t), width: self.width.lerp(other.width, t), offset: self.offset.lerp(other.offset, t) }
    }
}

impl Lerp for Shadow {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            color: self.color.lerp(other.color, t),
            offset: [self.offset[0].lerp(other.offset[0], t), self.offset[1].lerp(other.offset[1], t)],
            blur_radius: self.blur_radius.lerp(other.blur_radius, t),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceFrame { pub opacity: f32, pub scale: f32, pub offset: [f32; 2] }

impl SurfaceFrame {
    pub const SETTLED: Self = Self { opacity: 1.0, scale: 1.0, offset: [0.0, 0.0] };

    pub fn transform(self, pivot: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        ([0, 1].map(|axis| pivot[axis] * (1.0 - self.scale) + self.offset[axis]), [self.scale; 2])
    }
}

pub(crate) fn exit_frame(to: SurfaceFrame, transition: Transition, elapsed_ns: u64) -> Option<SurfaceFrame> {
    if to == SurfaceFrame::SETTLED { return None; }
    if transition.curve.spring_first_arrival().is_some_and(|arrival| elapsed_ns as f32 * 1e-9 >= arrival) { return None; }
    transition.progress(elapsed_ns).map(|progress| SurfaceFrame::SETTLED.lerp(to, progress.clamp(0.0, 1.0)))
}

impl Lerp for SurfaceFrame {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            opacity: self.opacity.lerp(other.opacity, t).clamp(0.0, 1.0), scale: self.scale.lerp(other.scale, t),
            offset: [0, 1].map(|axis| self.offset[axis].lerp(other.offset[axis], t)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TweenEntry<V> { from: V, to: V, transition: Transition, start_ns: u64 }

impl<V: Lerp> TweenEntry<V> {
    fn done(&self, now_ns: u64) -> bool { self.transition.progress(now_ns.saturating_sub(self.start_ns)).is_none() }
    fn sample(&self, now_ns: u64) -> (V, bool) {
        match self.transition.progress(now_ns.saturating_sub(self.start_ns)) {
            Some(progress) => (self.from.lerp(self.to, progress), false),
            None => (self.to, true),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ValueMotion { from: f32, to: f32, velocity: f32, transition: Transition, start_ns: u64 }

impl ValueMotion {
    fn state(&self, now_ns: u64) -> Option<(f32, f32)> {
        let elapsed = now_ns.saturating_sub(self.start_ns.saturating_add(self.transition.delay.as_nanos() as u64));
        let t = elapsed as f32 * 1e-9;
        if let Some((displacement, velocity)) = self.transition.curve.spring_state(self.from - self.to, self.velocity, t) {
            let (position, speed) = self.transition.prop.settle_tolerance();
            return (displacement.abs() >= position || velocity.abs() >= speed).then_some((self.to + displacement, velocity));
        }
        if elapsed >= self.transition.duration.as_nanos() as u64 { return None; }
        let duration = self.transition.duration.as_secs_f32();
        let at = |t: f32| self.from + (self.to - self.from) * self.transition.curve.sample(t / duration);
        Some((at(t), (at(t + 1e-3) - at(t)) * 1e3))
    }
}

#[derive(Clone, Debug)]
pub struct StyleTweens<K, V = Color> { entries: HashMap<K, TweenEntry<V>> }

impl<K, V> Default for StyleTweens<K, V> {
    fn default() -> Self { Self { entries: HashMap::new() } }
}

impl<K: Eq + Hash, V: Lerp + PartialEq> StyleTweens<K, V> {
    pub fn new() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn contains_key(&self, key: &K) -> bool { self.entries.contains_key(key) }
    pub fn target(&self, key: &K) -> Option<V> { self.entries.get(key).map(|entry| entry.to) }
    pub fn keys(&self) -> impl Iterator<Item = &K> { self.entries.keys() }
    pub fn remove(&mut self, key: &K) -> bool { self.entries.remove(key).is_some() }
    pub fn clear(&mut self) { self.entries.clear(); }

    pub fn set_target(&mut self, key: K, target: V, transition: Transition, now_ns: u64, reduced_motion: bool) {
        let effective = transition.effective(reduced_motion);
        if effective.is_instant() { self.entries.remove(&key); return; }
        let current = self.entries.get(&key).map(|e| e.sample(now_ns).0);
        if self.entries.get(&key).is_some_and(|e| e.to == target) { return; }
        let from = current.unwrap_or(target);
        if current.is_some() && from == target { self.entries.remove(&key); return; }
        self.entries.insert(key, TweenEntry { from, to: target, transition: effective, start_ns: now_ns });
    }

    pub fn start(&mut self, key: K, from: V, to: V, transition: Transition, now_ns: u64, reduced_motion: bool) {
        let effective = transition.effective(reduced_motion);
        if effective.is_instant() || from == to { self.entries.remove(&key); return; }
        self.entries.insert(key, TweenEntry { from, to, transition: effective, start_ns: now_ns });
    }

    pub fn sample(&self, key: &K, fallback: V, now_ns: u64) -> V {
        self.entries.get(key).map_or(fallback, |e| e.sample(now_ns).0)
    }

    pub fn step(&mut self, now_ns: u64) -> bool { self.step_retaining(now_ns, |_| true) }
    pub fn step_retaining(&mut self, now_ns: u64, keep: impl Fn(&K) -> bool) -> bool {
        self.entries.retain(|key, entry| !entry.done(now_ns) && keep(key));
        !self.entries.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct RetainedTweens<K, V> { entries: HashMap<K, TweenEntry<V>>, now_ns: u64 }

impl<K, V> Default for RetainedTweens<K, V> {
    fn default() -> Self { Self { entries: HashMap::new(), now_ns: 0 } }
}

impl<K: Eq + Hash, V: Lerp + PartialEq> RetainedTweens<K, V> {
    pub fn set_target(&mut self, key: K, target: V, initial: V, transition: Transition, now_ns: u64, reduced: bool) {
        self.now_ns = now_ns;
        let previous = self.entries.get(&key);
        if !reduced && previous.is_some_and(|e| e.to == target) { return; }
        let transition = transition.effective(reduced);
        let from = if transition.is_instant() { target } else { previous.map_or(initial, |e| e.sample(now_ns).0) };
        self.entries.insert(key, TweenEntry { from, to: target, transition, start_ns: now_ns });
    }
    pub fn target(&self, key: &K) -> Option<V> { self.entries.get(key).map(|entry| entry.to) }
    pub fn sample_at(&self, key: &K, fallback: V, now_ns: u64) -> V {
        self.entries.get(key).map_or(fallback, |entry| entry.sample(now_ns).0)
    }
    pub fn sample(&self, key: &K, fallback: V) -> V { self.sample_at(key, fallback, self.now_ns) }
    pub fn step(&mut self, now_ns: u64) { self.now_ns = now_ns; }
    pub fn active_at(&self, now_ns: u64) -> impl Iterator<Item = &K> {
        self.entries.iter().filter_map(move |(key, e)| (e.from != e.to && !e.done(now_ns)).then_some(key))
    }
    pub fn active(&self) -> impl Iterator<Item = &K> { self.active_at(self.now_ns) }
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) { self.entries.retain(|key, _| keep(key)); }
    pub fn clear(&mut self) { self.entries.clear(); }
}

const PRESS_SETTLE_MARGIN_NS: u64 = 150_000_000;

#[derive(Clone, Copy, Debug)]
struct PressEntry {
    slot: u8,
    from: f32,
    velocity: f32,
    target: f32,
    spring: Curve,
    start_ns: u64,
    settle_ns: Option<u64>,
}

impl PressEntry {
    fn sample(&self, now_ns: u64) -> (f32, f32) {
        let (scale, vel, _) = crate::motion::sample_scale_spring(
            self.from,
            self.velocity,
            self.target,
            self.spring,
            now_ns.saturating_sub(self.start_ns),
        );
        (scale, vel)
    }
}

pub(crate) trait TransitionResolver {
    fn resolve(
        &self,
        key: u64,
        interactive_bits: u8,
        target: Color,
        transition: Option<Transition>,
        now_ns: u64,
    ) -> Color;
    fn resolve_value(&self, key: u64, initial: Option<f32>, target: f32, transition: Option<Transition>, now_ns: u64) -> f32;
    fn current_value(&self, key: u64, target: f32, now_ns: u64) -> f32;
    fn resolve_settle(&self, key: u64, target: f32, held: bool, spring: crate::SpringParams, now_ns: u64) -> f32;
    fn present_settle(&self, key: u64, settle: crate::DragSettle, now_ns: u64) -> f32;
    fn resolve_surface(&self, key: u64, motion: SurfaceMotion, now_ns: u64) -> SurfaceFrame;
    fn resolve_press(
        &self,
        key: u64,
        pivot: [f32; 2],
        target: f32,
        active: bool,
        style: PressStyle,
        now_ns: u64,
    ) -> Option<crate::DeclaredScale>;
    fn resolve_ring(&self, key: u64, visible: bool, transition: Option<Transition>, now_ns: u64) -> (f32, Option<RingShape>);
    fn remember_ring(&self, key: u64, ring: RingShape);
    fn sync_list(&self, list: u64, entries: &[(u64, f32)]) -> Option<Vec<(u64, f32)>>;
    fn sync_page_stack(&self, sync: PageStackSync) -> PageMemory;
    fn reduced_motion(&self) -> bool;
    fn record_page(&self, stack: u64, page: u64, region: Arc<crate::paint::PaintedRegion>);
    fn record_page_motion(&self, stack: u64, slide: PageSlide);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageLayerMotion {
    Still(f32),
    Slide { from: f32, curve: Transition, started_ns: u64 },
    Settle { base: f32, scale: f32, extent: f32, settle: crate::DragSettle },
}

impl PageLayerMotion {
    pub fn offset_at(self, now_ns: u64) -> f32 {
        match self {
            Self::Still(offset) => offset,
            Self::Slide { from, curve, started_ns } => from * (1.0 - curve.progress(now_ns.saturating_sub(started_ns)).unwrap_or(1.0)),
            Self::Settle { base, scale, extent, settle } => {
                let value = if settle.is_held() {
                    settle.sample(now_ns)
                } else if settle.settling(now_ns) {
                    settle.sample(now_ns).clamp(0.0, extent)
                } else {
                    settle.target()
                };
                base + scale * value
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSlide {
    pub page: u64,
    pub motion: PageLayerMotion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSwipeHandoff {
    pub settle: crate::DragSettle,
    pub from_page: Option<u64>,
    pub committed: bool,
}

impl PageSwipeHandoff {
    pub const fn from_below(self, current_page: u64) -> bool {
        !(self.committed && !matches!(self.from_page, Some(page) if page == current_page))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PageStackSync {
    pub stack: u64,
    pub page: u64,
    pub direction: std::cmp::Ordering,
    pub now_ns: u64,
    pub animate: bool,
    pub reduced: bool,
    pub slide_curve: Option<Transition>,
    pub started_ns: Option<u64>,
    pub extent: f32,
    pub swipe: Option<PageSwipeHandoff>,
}

#[derive(Clone, Debug)]
pub(crate) struct SlidingPage {
    pub key: u64,
    pub region: Option<Arc<crate::paint::PaintedRegion>>,
    pub start: f32,
    pub end: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct PageShow {
    pub stack: u64,
    pub page: u64,
    pub direction: std::cmp::Ordering,
    pub curve: Transition,
    pub pane: Rect,
    pub vertical: bool,
    pub sign: f32,
    pub now_ns: u64,
    pub reduced: bool,
    pub swipe: Option<PageSwipeHandoff>,
}

pub(crate) fn page_travel(vertical: bool, leaving: Rect, pane: Rect, sign: f32) -> f32 {
    let (lead, trail) = if vertical {
        (leaving.max_y() - pane.y, pane.max_y() - leaving.y)
    } else {
        (leaving.max_x() - pane.x, pane.max_x() - leaving.x)
    };
    (if sign > 0.0 { lead } else { trail }).max((if vertical { pane.height } else { pane.width }).max(1.0))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PageMemory {
    pub below: Option<(u64, Arc<crate::paint::PaintedRegion>)>,
    pub leaving: Option<(u64, Arc<crate::paint::PaintedRegion>)>,
    pub changed: bool,
    pub direction: Option<std::cmp::Ordering>,
    pub started_ns: Option<u64>,
    pub live_start: f32,
    pub outgoing: Vec<SlidingPage>,
}

impl PageMemory {
    pub(crate) fn slide_travel(&self, pane: Rect, vertical: bool, dir: f32) -> f32 {
        let extent = (if vertical { pane.height } else { pane.width }).max(1.0);
        self.outgoing.iter().fold(extent, |acc, s| {
            let sign = if s.end < s.start { dir } else { -dir };
            acc.max(s.region.as_ref().map_or(extent, |region| page_travel(vertical, region.pane, pane, sign)))
        })
    }

    pub(crate) fn live_motion(&self, curve: Transition, pane: Rect, vertical: bool, dir: f32) -> PageLayerMotion {
        self.started_ns.map_or(PageLayerMotion::Still(0.0), |started_ns| PageLayerMotion::Slide {
            from: dir * self.slide_travel(pane, vertical, dir) * self.live_start,
            curve,
            started_ns,
        })
    }
}

const PAGE_HISTORY: usize = 8;

#[derive(Clone, Debug, Default)]
struct PageHistory {
    page: u64,
    painted: Option<Arc<crate::paint::PaintedRegion>>,
    below: Vec<(u64, Arc<crate::paint::PaintedRegion>)>,
    leaving: Option<(u64, Arc<crate::paint::PaintedRegion>)>,
    direction: Option<std::cmp::Ordering>,
    started_ns: Option<u64>,
    live_start: f32,
    outgoing: Vec<SlidingPage>,
    handoff: Option<PageSwipeHandoff>,
    slide: Option<PageSlide>,
}

impl PageHistory {
    fn clear_slide(&mut self) {
        (self.started_ns, self.live_start) = (None, 0.0);
        self.outgoing.clear();
    }

    fn show(&mut self, sync: PageStackSync) -> PageMemory {
        let PageStackSync { page, direction, now_ns, animate, reduced, slide_curve, started_ns, extent, swipe, .. } = sync;
        let (changed, sample_at) = (self.page != page, started_ns.unwrap_or(now_ns));
        let prev_progress = self.started_ns
            .and_then(|start| slide_curve.and_then(|curve| curve.progress(sample_at.saturating_sub(start))));
        let prev_swipe = if animate {
            if changed { self.handoff.take() } else { None }
        } else {
            self.handoff = swipe;
            None
        };
        if !animate || (!changed && prev_progress.is_none()) { self.clear_slide(); }
        if changed {
            let (mut active_outgoing, mut resumed_start) = (Vec::new(), None);
            let mut collect = |key: u64, region: Option<Arc<crate::paint::PaintedRegion>>, pos: f32| {
                if pos.abs() >= 1.0 - 1e-3 { return; }
                if key == page { resumed_start = Some(pos); } else { active_outgoing.push((key, region, pos)); }
            };
            let cur_live = if let Some(sw) = prev_swipe.filter(|_| animate) {
                self.outgoing.clear();
                let p = ((if reduced { sw.settle.reduced() } else { sw.settle }).sample(sample_at) / extent.max(1.0)).clamp(0.0, 1.0);
                let (live_pos, comp) = if sw.from_below(self.page) {
                    (p, self.below.last().cloned().map(|(k, r)| (k, r, -(1.0 - p))))
                } else {
                    (-(1.0 - p), self.leaving.clone().map(|(k, r)| (k, r, p)))
                };
                if let Some((k, r, pos)) = comp { collect(k, Some(r), pos); }
                live_pos
            } else if animate {
                for e in self.outgoing.drain(..) {
                    collect(e.key, e.region, prev_progress.map_or(e.end, |p| e.start + (e.end - e.start) * p));
                }
                prev_progress.map_or(0.0, |p| self.live_start * (1.0 - p))
            } else {
                self.outgoing.clear();
                0.0
            };
            let eff_dir = if direction == std::cmp::Ordering::Equal { page.cmp(&self.page) } else { direction };
            let sign = if eff_dir == std::cmp::Ordering::Greater { 1.0 } else { -1.0 };
            let old_page = self.page;
            self.direction = Some(direction);
            let left = self.painted.take();
            self.leaving = None;
            match direction {
                std::cmp::Ordering::Greater => if let Some(region) = left.as_ref() {
                    self.below.push((old_page, region.clone()));
                    if self.below.len() > PAGE_HISTORY { self.below.remove(0); }
                }
                std::cmp::Ordering::Less => {
                    self.leaving = left.as_ref().map(|r| (old_page, r.clone()));
                    while self.below.pop().is_some_and(|(key, _)| key != page) {}
                }
                std::cmp::Ordering::Equal => { self.leaving = left.as_ref().map(|r| (old_page, r.clone())); }
            }
            if animate {
                let new_live_start = resumed_start.unwrap_or(cur_live + sign);
                let (shift, old_visible) = (-new_live_start, cur_live.abs() < 1.0 - 1e-3);
                if new_live_start.abs() <= 1e-3 && active_outgoing.is_empty() && !old_visible {
                    self.clear_slide();
                } else {
                    (self.started_ns, self.live_start) = (Some(sample_at), new_live_start);
                    for (key, region, cur) in active_outgoing.drain(..) {
                        let end = if (cur + shift).abs() < 1.0 - 1e-3 && cur.abs() > 1e-3 { cur.signum() } else { cur + shift };
                        self.outgoing.push(SlidingPage { key, region, start: cur, end });
                    }
                    if old_visible {
                        self.outgoing.push(SlidingPage { key: old_page, region: left, start: cur_live, end: cur_live + shift });
                    }
                }
            }
            self.page = page;
        }
        PageMemory {
            below: self.below.last().cloned(),
            leaving: self.leaving.clone(),
            changed,
            direction: self.direction,
            started_ns: self.started_ns,
            live_start: self.live_start,
            outgoing: self.outgoing.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RingShape { pub ring: FocusRing, pub rect: Rect, pub radii: Radii, pub shape: ShapeKind }

impl RingShape {
    pub(crate) fn faded(self, progress: f32) -> FocusRing {
        let ring = self.ring;
        FocusRing { color: ring.color.with_alpha(ring.color.0[3] * progress), width: ring.width * progress, offset: ring.offset + ring.width * (1.0 - progress) }
    }
}

#[derive(Clone, Debug, Default)]
struct ListMemory { entries: Vec<(u64, f32)> }

#[derive(Clone, Debug)]
pub struct ControlTransitions<O> {
    tweens: StyleTweens<u64, Color>,
    last_targets: HashMap<u64, (Color, u8)>,
    values: HashMap<u64, ValueMotion>,
    value_targets: HashMap<u64, f32>,
    settles: HashMap<u64, crate::DragSettle>,
    fingers: HashMap<u64, crate::DragVelocity<1>>,
    surfaces: StyleTweens<u64, SurfaceFrame>,
    presses: HashMap<u64, PressEntry>,
    pub(crate) retiring: HashMap<u64, SurfaceFrame>,
    rings: HashMap<u64, RingShape>,
    lists: HashMap<u64, ListMemory>,
    pages: HashMap<u64, PageHistory>,
    painted: HashMap<u64, O>,
    previously_painted: HashSet<u64>,
    key_owners: HashMap<u64, O>,
    active_owners: HashMap<u64, O>,
    current_owner: Option<O>,
    reduced_motion: bool,
    theme_epoch: u64,
}

impl<O> Default for ControlTransitions<O> {
    fn default() -> Self {
        Self {
            tweens: StyleTweens::new(),
            last_targets: HashMap::new(),
            values: HashMap::new(),
            value_targets: HashMap::new(),
            settles: HashMap::new(),
            fingers: HashMap::new(),
            surfaces: StyleTweens::new(),
            presses: HashMap::new(),
            retiring: HashMap::new(),
            rings: HashMap::new(),
            lists: HashMap::new(),
            pages: HashMap::new(),
            painted: HashMap::new(),
            previously_painted: HashSet::new(),
            key_owners: HashMap::new(),
            active_owners: HashMap::new(),
            current_owner: None,
            reduced_motion: false,
            theme_epoch: 0,
        }
    }
}

impl<O: Clone> ControlTransitions<O> {
    pub fn new() -> Self { Self::default() }
    pub fn has_active(&self) -> bool {
        !self.tweens.is_empty() || !self.values.is_empty() || !self.surfaces.is_empty()
            || self.settles.values().any(crate::DragSettle::is_moving)
    }
    pub fn active_count(&self) -> usize { self.tweens.len() + self.values.len() + self.surfaces.len() }
    pub fn handoff_page_swipe(&mut self, owner: &O, stack: u64, handoff: Option<PageSwipeHandoff>)
    where
        O: std::hash::Hash,
    {
        if let Some(history) = self.pages.get_mut(&crate::tree::hash_key((owner, stack))) {
            history.handoff = handoff;
        }
    }

    pub fn page_slide(&self, owner: &O, stack: u64) -> Option<PageSlide>
    where
        O: std::hash::Hash,
    {
        self.pages.get(&crate::tree::hash_key((owner, stack))).and_then(|history| history.slide)
    }

    pub fn show_page(&mut self, owner: &O, show: PageShow) -> PageSlide
    where
        O: std::hash::Hash,
    {
        let key = crate::tree::hash_key((owner, show.stack));
        self.key_owners.insert(key, owner.clone());
        let history = self.pages.entry(key).or_insert_with(|| PageHistory { page: show.page, ..PageHistory::default() });
        let extent = (if show.vertical { show.pane.height } else { show.pane.width }).max(1.0);
        let memory = history.show(PageStackSync {
            stack: show.stack, page: show.page, direction: show.direction, now_ns: show.now_ns, animate: show.swipe.is_none(),
            reduced: show.reduced, slide_curve: Some(show.curve), started_ns: Some(show.now_ns), extent, swipe: show.swipe,
        });
        let slide = PageSlide { page: show.page, motion: memory.live_motion(show.curve, show.pane, show.vertical, show.sign) };
        history.slide = Some(slide);
        slide
    }

    pub fn reduced_motion(&self) -> bool { self.reduced_motion }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.tweens.clear();
            self.values.clear();
            self.settles.clear();
            self.fingers.clear();
            self.surfaces.clear();
            self.presses.clear();
            for history in self.pages.values_mut() {
                history.clear_slide();
            }
            self.active_owners.clear();
        }
    }

    pub fn sync_theme_epoch(&mut self, epoch: u64) {
        if self.theme_epoch != epoch {
            self.theme_epoch = epoch;
            self.tweens.clear();
            self.last_targets.clear();
            self.values.clear();
            self.value_targets.clear();
            self.settles.clear();
            self.fingers.clear();
            self.rings.clear();
            self.lists.clear();
            self.pages.clear();
            self.key_owners.clear();
            self.active_owners.clear();
        }
    }

    pub(crate) fn set_current_owner(&mut self, owner: Option<O>) where O: PartialEq {
        for key in self.previously_painted.drain() {
            self.surfaces.remove(&key);
            self.presses.remove(&key);
            self.active_owners.remove(&key);
        }
        if let Some(owner) = &owner {
            self.painted.retain(|key, painter| painter != owner || !self.previously_painted.insert(*key));
        }
        self.current_owner = owner;
    }

    pub(crate) fn retain_painted(&mut self, mut keep: impl FnMut(&O) -> bool, mut bump_owner: impl FnMut(&O)) {
        let surfaces = &mut self.surfaces;
        let presses = &mut self.presses;
        self.painted.retain(|key, owner| {
            if keep(owner) {
                true
            } else {
                surfaces.remove(key);
                if presses.remove(key).is_some() {
                    bump_owner(owner);
                }
                false
            }
        });
    }

    pub fn press_scale_at(&self, key: u64, now_ns: u64) -> f32 {
        if self.reduced_motion { return 1.0; }
        self.presses.get(&key).map_or(1.0, |entry| entry.sample(now_ns).0)
    }

    pub(crate) fn press_owners(&self) -> Vec<O> {
        self.presses.keys().filter_map(|key| self.painted.get(key).cloned()).collect()
    }

    fn next_free_press_slot(&self) -> Option<u8> {
        let mut used = 0u16;
        for entry in self.presses.values() {
            used |= 1u16 << entry.slot;
        }
        (0..ctk_scene::PRESS_TRANSFORM_SLOTS as u8).find(|&slot| (used & (1u16 << slot)) == 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_press_for(
        &mut self,
        owner: &O,
        key: u64,
        pivot: [f32; 2],
        target: f32,
        active: bool,
        style: PressStyle,
        now_ns: u64,
    ) -> Option<crate::DeclaredScale> {
        if self.reduced_motion {
            self.presses.remove(&key);
            self.painted.remove(&key);
            self.previously_painted.remove(&key);
            return None;
        }
        let declare = |entry: &PressEntry, target: f32| crate::DeclaredScale {
            key,
            transform: ctk_scene::TransformId::press_slot(entry.slot as usize),
            pivot,
            target,
            spring: entry.spring,
            started_ns: entry.start_ns,
        };
        if active {
            if let Some(entry) = self.presses.get_mut(&key) {
                self.painted.insert(key, owner.clone());
                self.previously_painted.remove(&key);
                if entry.settle_ns.is_some() || (entry.target - target).abs() > 1e-4 {
                    let (cur, vel) = entry.sample(now_ns);
                    *entry = PressEntry {
                        slot: entry.slot, from: cur, velocity: vel, target,
                        spring: style.press, start_ns: now_ns, settle_ns: None,
                    };
                }
                return Some(declare(entry, entry.target));
            }
            let slot = self.next_free_press_slot()?;
            self.painted.insert(key, owner.clone());
            self.previously_painted.remove(&key);
            let entry = PressEntry {
                slot, from: 1.0, velocity: 0.0, target,
                spring: style.press, start_ns: now_ns, settle_ns: None,
            };
            self.presses.insert(key, entry);
            return Some(declare(&entry, entry.target));
        }
        let entry = self.presses.get_mut(&key)?;
        let Some(deadline) = entry.settle_ns else {
            let (cur, vel) = entry.sample(now_ns);
            let settle_s = style.release
                .spring_settle_from(cur - 1.0, vel, AnimProp::Scale.settle_tolerance().0)
                .unwrap_or(0.25);
            let deadline = now_ns
                .saturating_add((settle_s * 1e9) as u64)
                .saturating_add(PRESS_SETTLE_MARGIN_NS);
            *entry = PressEntry {
                slot: entry.slot, from: cur, velocity: vel, target: 1.0,
                spring: style.release, start_ns: now_ns, settle_ns: Some(deadline),
            };
            self.painted.insert(key, owner.clone());
            self.previously_painted.remove(&key);
            return Some(declare(entry, 1.0));
        };
        if now_ns >= deadline {
            self.presses.remove(&key);
            self.painted.remove(&key);
            self.previously_painted.remove(&key);
            return None;
        }
        self.painted.insert(key, owner.clone());
        self.previously_painted.remove(&key);
        Some(declare(entry, 1.0))
    }

    pub fn resolve_surface_for(&mut self, owner: &O, key: u64, motion: SurfaceMotion, now_ns: u64) -> SurfaceFrame {
        if self.painted.insert(key, owner.clone()).is_none() && !self.previously_painted.remove(&key) {
            self.surfaces.start(key, self.retiring.get(&key).copied().unwrap_or(motion.from), SurfaceFrame::SETTLED, motion.enter, now_ns, self.reduced_motion);
        }
        if self.surfaces.contains_key(&key) { self.active_owners.insert(key, owner.clone()); }
        self.surfaces.sample(&key, SurfaceFrame::SETTLED, now_ns)
    }

    pub fn retain_owners(&mut self, mut keep: impl FnMut(&O) -> bool) {
        self.retain_painted(&mut keep, |_| {});
        self.key_owners.retain(|key, owner| {
            if keep(owner) {
                true
            } else {
                self.last_targets.remove(key);
                self.tweens.remove(key);
                self.value_targets.remove(key);
                self.values.remove(key);
                self.settles.remove(key);
                self.fingers.remove(key);
                self.rings.remove(key);
                self.lists.remove(key);
                self.pages.remove(key);
                self.active_owners.remove(key);
                false
            }
        });
    }

    pub fn step(&mut self, now_ns: u64, mut bump_owner: impl FnMut(&O)) -> bool {
        let settled: Vec<u64> = self
            .presses
            .iter()
            .filter_map(|(&key, entry)| {
                entry.settle_ns.is_some_and(|deadline| now_ns >= deadline).then_some(key)
            })
            .collect();
        for key in settled {
            self.presses.remove(&key);
            if let Some(owner) = self.painted.remove(&key) {
                bump_owner(&owner);
            }
        }
        if !self.has_active() {
            return false;
        }
        for owner in self.active_owners.values() {
            bump_owner(owner);
        }
        self.values.retain(|_, motion| motion.state(now_ns).is_some());
        self.settles.values_mut().for_each(|settle| { settle.finish(now_ns); });
        self.settles.retain(|_, settle| settle.is_moving() || settle.is_held());
        let settling = self.settles.values().any(crate::DragSettle::is_moving);
        let active = self.tweens.step(now_ns) | !self.values.is_empty() | self.surfaces.step(now_ns) | settling;
        let settles = &self.settles;
        self.active_owners.retain(|key, _| self.tweens.contains_key(key) || self.values.contains_key(key) || self.surfaces.contains_key(key)
            || settles.get(key).is_some_and(crate::DragSettle::is_moving));
        active
    }

    pub fn resolve_value_for(&mut self, owner: &O, key: u64, initial: Option<f32>, target: f32, transition: Option<Transition>, now_ns: u64) -> f32 {
        self.key_owners.insert(key, owner.clone());
        let stored = self.value_targets.insert(key, target);
        let Some(previous) = initial.or(stored) else { return target };
        if previous != target {
            let (from, velocity) = match initial {
                Some(_) => (previous, 0.0),
                None => self.values.get(&key).and_then(|motion| motion.state(now_ns)).unwrap_or((previous, 0.0)),
            };
            match transition.filter(|_| !self.reduced_motion) {
                Some(transition) => { self.values.insert(key, ValueMotion { from, to: target, velocity, transition, start_ns: now_ns }); }
                None => { self.values.remove(&key); }
            }
        }
        let Some((value, _)) = self.values.get(&key).and_then(|motion| motion.state(now_ns)) else { return target };
        self.active_owners.insert(key, owner.clone());
        value
    }

    pub fn resolve_settle_for(&mut self, owner: &O, key: u64, target: f32, held: bool, spring: crate::SpringParams, now_ns: u64) -> f32 {
        self.key_owners.insert(key, owner.clone());
        let reduced = self.reduced_motion;
        let settle = self.settles.entry(key).or_insert_with(|| crate::DragSettle::at(target));
        let spec = crate::settle::free_spec(spring);
        if held {
            let finger = self.fingers.entry(key).or_default();
            if !settle.is_held() { settle.press_at(finger, now_ns, now_ns); }
            settle.drag_at(finger, &spec, target, now_ns, now_ns, reduced);
        } else {
            settle.retarget(self.fingers.remove(&key).as_ref(), &spec, target, now_ns, reduced);
        }
        if settle.settling(now_ns) { self.active_owners.insert(key, owner.clone()); }
        settle.sample(now_ns)
    }

    pub fn present_settle_for(&mut self, owner: &O, key: u64, settle: crate::DragSettle, now_ns: u64) -> f32 {
        self.key_owners.insert(key, owner.clone());
        let settle = if self.reduced_motion { settle.reduced() } else { settle };
        let value = settle.sample(now_ns);
        if settle.settling(now_ns) {
            self.settles.insert(key, settle);
            self.active_owners.insert(key, owner.clone());
        } else {
            self.settles.remove(&key);
            self.active_owners.remove(&key);
        }
        value
    }

    pub(crate) fn sync_list_for(&mut self, owner: &O, list: u64, entries: &[(u64, f32)]) -> Option<Vec<(u64, f32)>> {
        self.key_owners.insert(list, owner.clone());
        match self.lists.entry(list) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(ListMemory { entries: entries.to_vec() });
                None
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let memory = slot.get_mut();
                let same_order = memory.entries.len() == entries.len()
                    && memory.entries.iter().zip(entries).all(|((old, _), (new, _))| old == new);
                if same_order {
                    memory.entries.clear();
                    memory.entries.extend_from_slice(entries);
                    return None;
                }
                Some(std::mem::replace(&mut memory.entries, entries.to_vec()))
            }
        }
    }

    pub fn resolve_for(
        &mut self,
        owner: &O,
        key: u64,
        interactive_bits: u8,
        target: Color,
        transition: Option<Transition>,
        now_ns: u64,
    ) -> Color {
        self.key_owners.insert(key, owner.clone());
        match self.last_targets.get(&key).copied() {
            None => {
                self.last_targets.insert(key, (target, interactive_bits));
                target
            }
            Some((prev, prev_bits)) if prev == target => {
                if prev_bits != interactive_bits {
                    self.last_targets.insert(key, (target, interactive_bits));
                }
                let sampled = self.tweens.sample(&key, target, now_ns);
                if !self.tweens.contains_key(&key) {
                    self.active_owners.remove(&key);
                }
                sampled
            }
            Some((prev, prev_bits)) => {
                let from = self.tweens.sample(&key, prev, now_ns);
                self.last_targets.insert(key, (target, interactive_bits));
                let interactive_change = prev_bits != interactive_bits;
                if interactive_change
                    && let Some(tr) = transition
                    && !self.reduced_motion
                {
                    self.tweens.start(key, from, target, tr, now_ns, false);
                    if self.tweens.contains_key(&key) {
                        self.active_owners.insert(key, owner.clone());
                        return self.tweens.sample(&key, target, now_ns);
                    }
                }
                self.tweens.remove(&key);
                self.active_owners.remove(&key);
                target
            }
        }
    }
}

impl<O: Clone + std::hash::Hash> TransitionResolver for RefCell<ControlTransitions<O>> {
    fn resolve(
        &self,
        key: u64,
        interactive_bits: u8,
        target: Color,
        transition: Option<Transition>,
        now_ns: u64,
    ) -> Color {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else {
            return target;
        };
        this.resolve_for(&owner, key, interactive_bits, target, transition, now_ns)
    }

    fn resolve_value(&self, key: u64, initial: Option<f32>, target: f32, transition: Option<Transition>, now_ns: u64) -> f32 {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return target };
        this.resolve_value_for(&owner, crate::tree::hash_key((&owner, key)), initial, target, transition, now_ns)
    }

    fn current_value(&self, key: u64, target: f32, now_ns: u64) -> f32 {
        let this = self.borrow();
        let Some(owner) = this.current_owner.as_ref() else { return target };
        this.values.get(&crate::tree::hash_key((owner, key))).and_then(|motion| motion.state(now_ns)).map_or(target, |(value, _)| value)
    }

    fn resolve_settle(&self, key: u64, target: f32, held: bool, spring: crate::SpringParams, now_ns: u64) -> f32 {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return target };
        this.resolve_settle_for(&owner, crate::tree::hash_key((&owner, key)), target, held, spring, now_ns)
    }

    fn present_settle(&self, key: u64, settle: crate::DragSettle, now_ns: u64) -> f32 {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return settle.sample(now_ns) };
        this.present_settle_for(&owner, crate::tree::hash_key((&owner, key)), settle, now_ns)
    }

    fn resolve_surface(&self, key: u64, motion: SurfaceMotion, now_ns: u64) -> SurfaceFrame {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return SurfaceFrame::SETTLED };
        this.resolve_surface_for(&owner, crate::tree::hash_key((&owner, key)), motion, now_ns)
    }

    fn resolve_press(
        &self,
        key: u64,
        pivot: [f32; 2],
        target: f32,
        active: bool,
        style: PressStyle,
        now_ns: u64,
    ) -> Option<crate::DeclaredScale> {
        let mut this = self.borrow_mut();
        let owner = this.current_owner.clone()?;
        let scoped = crate::tree::hash_key((&owner, key));
        this.resolve_press_for(&owner, scoped, pivot, target, active, style, now_ns)
    }

    fn resolve_ring(&self, key: u64, visible: bool, transition: Option<Transition>, now_ns: u64) -> (f32, Option<RingShape>) {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return (f32::from(u8::from(visible)), None) };
        let key = crate::tree::hash_key((&owner, key));
        let progress = this.resolve_value_for(&owner, crate::tree::hash_key((key, "ring")), None, f32::from(u8::from(visible)), transition, now_ns);
        (progress, this.rings.get(&key).copied())
    }

    fn remember_ring(&self, key: u64, ring: RingShape) {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return };
        let key = crate::tree::hash_key((&owner, key));
        this.key_owners.insert(key, owner);
        this.rings.insert(key, ring);
    }

    fn sync_list(&self, list: u64, entries: &[(u64, f32)]) -> Option<Vec<(u64, f32)>> {
        let mut this = self.borrow_mut();
        let owner = this.current_owner.clone()?;
        this.sync_list_for(&owner, crate::tree::hash_key((&owner, list)), entries)
    }

    fn sync_page_stack(&self, sync: PageStackSync) -> PageMemory {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return PageMemory::default() };
        let key = crate::tree::hash_key((&owner, sync.stack));
        this.key_owners.insert(key, owner);
        this.pages
            .entry(key)
            .or_insert_with(|| PageHistory { page: sync.page, ..PageHistory::default() })
            .show(sync)
    }

    fn reduced_motion(&self) -> bool { self.borrow().reduced_motion }

    fn record_page(&self, stack: u64, page: u64, region: Arc<crate::paint::PaintedRegion>) {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return };
        if let Some(memory) = this.pages.get_mut(&crate::tree::hash_key((&owner, stack))).filter(|memory| memory.page == page) { memory.painted = Some(region); }
    }

    fn record_page_motion(&self, stack: u64, slide: PageSlide) {
        let mut this = self.borrow_mut();
        let Some(owner) = this.current_owner.clone() else { return };
        if let Some(memory) = this.pages.get_mut(&crate::tree::hash_key((&owner, stack))).filter(|memory| memory.page == slide.page) { memory.slide = Some(slide); }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use super::*;
    use crate::anim::{AnimProp, Curve};

    #[test]
    fn springs_settle_by_epsilon_within_their_analytic_time_at_any_frame_rate_and_snap_under_reduced_motion() {
        use crate::anim::{SPRING_EPSILON, SpringParams};
        let ms = 1_000_000u64;
        let uneven: Vec<u64> = [7, 23, 4, 16, 41, 9, 2, 33, 12, 17].iter().cycle().take(400).map(|step| step * ms / 2).collect();
        let rates = [vec![16_666_667; 400], vec![8_333_333; 800], uneven];
        for params in [SpringParams::new(1.0, 1.0, 500.0), SpringParams::new(1.0, 1.0, 800.0), SpringParams::new(0.8, 1.0, 400.0)] {
            let spring = Transition::spring(AnimProp::Opacity, params.curve());
            let settle = (params.curve().spring_settle_seconds().expect("a spring settles") * 1e9) as u64;
            let mut probes: Vec<Vec<f32>> = Vec::new();
            for frames in &rates {
                let mut tweens = StyleTweens::<u8, f32>::new();
                tweens.start(0, 0.0, 1.0, spring, 0, false);
                let (mut now, mut peak) = (0u64, 0.0f32);
                for step in frames {
                    now += step;
                    peak = peak.max(tweens.sample(&0, 1.0, now));
                    if !tweens.step(now) { break; }
                }
                assert!(now >= settle && now - settle <= frames.iter().copied().max().unwrap(), "{params:?} settles at its analytic time {settle} ns, not at {now}");
                assert_eq!(tweens.sample(&0, 1.0, now), 1.0);
                assert!((spring.progress(settle - ms).unwrap() - 1.0).abs() < SPRING_EPSILON * 2.0, "{params:?} is within epsilon of its target when it settles");
                assert_eq!(peak > 1.0, params.damping_ratio < 1.0, "{params:?} overshoots only when underdamped");
                let mut probe = StyleTweens::<u8, f32>::new();
                probe.start(0, 0.0, 1.0, spring, 0, false);
                probes.push([30, 90, 180].map(|t| probe.sample(&0, 1.0, t * ms)).to_vec());
            }
            assert!(probes.windows(2).all(|pair| pair[0] == pair[1]), "a spring is solved from elapsed time, so every frame rate samples the same curve");
            let mut reduced = StyleTweens::<u8, f32>::new();
            reduced.start(0, 0.0, 1.0, spring, 0, true);
            assert_eq!((reduced.sample(&0, 1.0, 0), reduced.step(0)), (1.0, false), "low motion snaps a spring to its target");
        }
    }

    #[test]
    fn lerp_covers_continuous_types_and_style_tweens_advance() {
        let (a, b) = (Color::rgba(0.0, 0.5, 1.0, 0.0), Color::rgba(1.0, 0.5, 0.0, 1.0));
        assert_eq!(a.lerp(b, 0.5), Color::rgba(0.5, 0.5, 0.5, 0.5));
        assert_eq!(Border { color: a, width: 1.0 }.lerp(Border { color: b, width: 3.0 }, 0.5).width, 2.0);
        assert_eq!(FocusRing { color: a, width: 1.0, offset: 0.0 }.lerp(FocusRing { color: b, width: 3.0, offset: 2.0 }, 0.5).offset, 1.0);
        assert_eq!(Shadow { color: a, offset: [0.0, 2.0], blur_radius: 4.0 }.lerp(Shadow { color: b, offset: [2.0, 6.0], blur_radius: 12.0 }, 0.5).blur_radius, 8.0);

        let mut tweens = StyleTweens::new();
        let tr = Transition::new(AnimProp::Opacity, Curve::Smoothstep, Duration::from_millis(100));
        tweens.start(1u32, a, b, tr, 0, false);
        tweens.start(2, b, a, tr, 0, false);
        assert_eq!(tweens.target(&1), Some(b));
        assert_eq!(tweens.sample(&1, b, 50_000_000), Color::rgba(0.5, 0.5, 0.5, 0.5));
        assert!(tweens.step_retaining(50_000_000, |&id| id == 1));
        assert_eq!(tweens.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!(tweens.target(&2), None);
        assert!(!tweens.step(100_000_000));
        assert!(tweens.is_empty());
    }

    #[test]
    fn retained_tweens_keep_settled_targets_and_retarget_from_the_actual_sample() {
        let mut tweens = RetainedTweens::<u32, f32>::default();
        let tr = Transition::new(AnimProp::Scale, Curve::Smoothstep, Duration::from_millis(100));
        tweens.set_target(7, 1., 1., tr, 0, false);
        assert!(tweens.active().next().is_none());
        tweens.set_target(7, 1.04, 1.04, tr, 1, false);
        tweens.step(50_000_001);
        let middle = tweens.sample(&7, 0.);
        assert!(middle > 1. && middle < 1.04);
        assert_eq!(tweens.active().copied().collect::<Vec<_>>(), [7]);
        tweens.set_target(7, 1., 1., tr, 50_000_001, false);
        assert_eq!(tweens.sample(&7, 0.), middle);
        tweens.step(150_000_001);
        assert_eq!(tweens.target(&7), Some(1.));
        assert_eq!(tweens.sample(&7, 0.), 1.);
        assert!(tweens.active().next().is_none());
        tweens.set_target(7, 1.04, 1.04, tr, 160_000_000, true);
        assert_eq!(tweens.sample(&7, 0.), 1.04);
        assert!(tweens.active().next().is_none());
        tweens.retain(|_| false);
        assert_eq!(tweens.target(&7), None);
    }

    #[test]
    fn control_transitions_animate_settle_prune_and_respect_reduced_motion() {
        let mut trs = ControlTransitions::<u32>::new();
        let tr = Transition::new(AnimProp::Opacity, Curve::Smoothstep, Duration::from_millis(150));
        let rest = Color::TRANSPARENT;
        let hover = Color::rgba(1.0, 1.0, 1.0, 0.10);

        assert_eq!(trs.resolve_for(&7, 42, 0, rest, Some(tr), 0), rest);
        assert!(!trs.has_active());

        assert_eq!(trs.resolve_for(&7, 42, 0, hover, Some(tr), 5_000_000), hover);
        assert!(!trs.has_active());
        assert_eq!(trs.resolve_for(&7, 42, 0, rest, Some(tr), 8_000_000), rest);
        assert!(!trs.has_active());

        let start = trs.resolve_for(&7, 42, 1, hover, Some(tr), 10_000_000);
        assert_eq!(start, rest);
        assert!(trs.has_active());

        let mut bumped = Vec::new();
        assert!(trs.step(85_000_000, |&o| bumped.push(o)));
        assert_eq!(bumped, vec![7]);
        let mid = trs.resolve_for(&7, 42, 1, hover, Some(tr), 85_000_000);
        assert!(mid.0[3] > rest.0[3] && mid.0[3] < hover.0[3]);

        bumped.clear();
        assert!(!trs.step(160_000_000, |&o| bumped.push(o)));
        assert_eq!(bumped, vec![7]);
        let end = trs.resolve_for(&7, 42, 1, hover, Some(tr), 160_000_000);
        assert_eq!(end, hover);
        assert!(!trs.has_active());

        let _ = trs.resolve_for(&7, 42, 0, rest, Some(tr), 200_000_000);
        assert!(trs.has_active());
        trs.retain_owners(|&o| o != 7);
        assert!(!trs.has_active());

        trs.set_reduced_motion(true);
        assert_eq!(trs.resolve_for(&9, 99, 0, rest, Some(tr), 300_000_000), rest);
        assert_eq!(trs.resolve_for(&9, 99, 1, hover, Some(tr), 310_000_000), hover);
        assert!(!trs.has_active());
    }

    #[test]
    fn value_transitions_cut_without_a_transition_and_retarget_from_the_current_sample() {
        let mut trs = ControlTransitions::<u32>::new();
        let tr = Transition::new(AnimProp::Translation, Curve::FAST_OUT_SLOW_IN, Duration::from_millis(100));
        assert_eq!(trs.resolve_value_for(&3, 5, None, 0.0, Some(tr), 0), 0.0);
        assert_eq!(trs.resolve_value_for(&3, 5, None, 40.0, None, 10), 40.0);
        assert!(!trs.has_active());
        assert_eq!(trs.resolve_value_for(&3, 5, None, 100.0, Some(tr), 20), 40.0);
        let mut bumped = Vec::new();
        assert!(trs.step(70_000_020, |&o| bumped.push(o)));
        assert_eq!(bumped, [3]);
        let mid = trs.resolve_value_for(&3, 5, None, 100.0, Some(tr), 70_000_020);
        assert!(mid > 40.0 + 60.0 * Curve::FAST_OUT_SLOW_IN.sample(0.69) && mid < 100.0, "{mid}");
        let back = trs.resolve_value_for(&3, 5, None, 0.0, Some(tr), 70_000_020);
        assert_eq!(back, mid);
        assert!(!trs.step(170_000_020, |_| {}));
        assert_eq!(trs.resolve_value_for(&3, 5, None, 0.0, Some(tr), 170_000_020), 0.0);
        trs.set_reduced_motion(true);
        assert_eq!(trs.resolve_value_for(&3, 5, None, 1.0, Some(tr), 180_000_000), 1.0);
        assert!(!trs.has_active());
        assert!((Curve::EASE_OUT_QUAD.sample(0.5) - 0.7713).abs() < 1e-3);
        trs.set_reduced_motion(false);
        let spring = Transition::spring(AnimProp::Translation, Curve::critical_spring(15.0));
        assert_eq!((trs.resolve_value_for(&4, 6, None, 72.0, Some(spring), 0), trs.resolve_value_for(&4, 6, None, 0.0, Some(spring), 0)), (72.0, 72.0));
        let early = trs.resolve_value_for(&4, 6, None, 0.0, Some(spring), 50_000_000);
        assert!((early - 72.0 * 1.75 * (-0.75f32).exp()).abs() < 1e-3, "{early}");
        assert_eq!(trs.resolve_value_for(&4, 6, None, 72.0, Some(spring), 50_000_000), early);
        assert!(trs.resolve_value_for(&4, 6, None, 72.0, Some(spring), 60_000_000) < early, "a retarget keeps the spring's velocity");
    }
}
