use super::*;
use contact_gestures::{Axis, Contacts, ControlMotion, Intent, Joinable, PairMotion, Phase, Policy};

pub(crate) struct GestureTick<Msg> {
    pub(crate) source: PointerSource,
    pub(crate) update: Update<Msg>,
    pub(crate) transition: CaptureTransition,
}

pub(super) struct CaptionHandle {
    origin: [f32; 2],
    grant: Option<crate::PressGrant>,
    claims: GestureOffers,
}

pub enum ClaimProgress<T> { Pending, Declined, Accepted(T), Cancelled }
type DirectionTracker<C> = dyn for<'a> FnMut(&mut <C as Component>::EventCtx<'a>, &PointerEvent, Axis) -> ClaimProgress<ComponentHit<C>> + Send;
pub struct DirectionalClaim<C: Component> {
    pub axes: [bool; 2],
    pub track: Box<DirectionTracker<C>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragClaim {
    Horizontal,
    Vertical,
    Both,
    ExitOrHold,
    Direct,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LeafOffers {
    pub gestures: Option<GestureOffers>,
    pub tap: Option<crate::TapBinding>,
    pub drag_keeps: Option<ctk_scene::SteerKey>,
}

impl LeafOffers {
    pub const NONE: Self = Self { gestures: None, tap: None, drag_keeps: None };
    pub const fn gestures(offers: GestureOffers) -> Self { Self { gestures: Some(offers), tap: None, drag_keeps: None } }
    pub const fn tap(tap: crate::TapBinding) -> Self { Self { gestures: None, tap: Some(tap), drag_keeps: None } }
    pub const fn with_tap(mut self, tap: crate::TapBinding) -> Self { self.tap = Some(tap); self }
    pub const fn maybe_tap(mut self, tap: Option<crate::TapBinding>) -> Self { self.tap = tap; self }
    pub const fn with_gestures(mut self, gestures: Option<GestureOffers>) -> Self { self.gestures = gestures; self }
    pub const fn with_drag_keeps(mut self, key: Option<ctk_scene::SteerKey>) -> Self { self.drag_keeps = key; self }
    pub const fn drag_keeps(mut self, key: ctk_scene::SteerKey) -> Self { self.drag_keeps = Some(key); self }
}

impl From<GestureOffers> for LeafOffers {
    fn from(offers: GestureOffers) -> Self { Self::gestures(offers) }
}

impl From<Option<GestureOffers>> for LeafOffers {
    fn from(gestures: Option<GestureOffers>) -> Self { Self { gestures, tap: None, drag_keeps: None } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GestureOffers(u16);
impl GestureOffers {
    const HORIZONTAL_BIT: u16 = 4;
    const VERTICAL_BIT: u16 = 8;
    const DRAG_BITS: u16 = Self::HORIZONTAL_BIT | Self::VERTICAL_BIT;
    const DRAG_AFTER_HOLD: u16 = 1 << 12;
    const SCROLL_H: u16 = 1 << 9;
    const SCROLL_V: u16 = 1 << 14;
    const SCROLL_MASK: u16 = Self::SCROLL_H | Self::SCROLL_V;
    const PREFER_SCROLL: u16 = 1 << 10;
    const NEEDS_COMPETITOR: u16 = 1 << 11;
    const PRESS: u16 = 1 << 13;
    const ADJUST: u16 = 1 << 15;
    pub const NONE: Self = Self(0);
    pub const TAP: Self = Self(1);
    pub const HOLD: Self = Self(2);
    pub const HOLD_DRAG: Self = Self(Self::HOLD.0 | Self::DRAG_AFTER_HOLD);
    pub const HOLD_PICKUP: Self = Self(Self::DRAG_AFTER_HOLD);
    pub const MULTI_TAP: Self = Self(16);
    pub const MULTI_HOLD: Self = Self(32);
    pub const TRANSFORM: Self = Self(64);
    pub const QUICK_PINCH: Self = Self(128);
    pub const SCRUB: Self = Self(256);
    const CHORDS: u16 = Self::MULTI_TAP.0 | Self::MULTI_HOLD.0 | Self::TRANSFORM.0 | Self::QUICK_PINCH.0 | Self::SCRUB.0;
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn drag(claim: DragClaim) -> Self {
        match claim {
            DragClaim::Horizontal => Self(Self::HORIZONTAL_BIT),
            DragClaim::Vertical => Self(Self::VERTICAL_BIT),
            DragClaim::Both => Self(Self::DRAG_BITS),
            DragClaim::ExitOrHold => Self(Self::DRAG_BITS | Self::PREFER_SCROLL),
            DragClaim::Direct => Self(Self::TAP.0 | Self::DRAG_BITS | Self::PRESS),
        }
    }
    pub const fn scroll(axis: Axis) -> Self {
        Self(match axis { Axis::Horizontal => Self::SCROLL_H, Axis::Vertical => Self::SCROLL_V })
    }
    pub const fn adjust(claim: DragClaim) -> Self {
        Self(Self::drag(claim).0 | Self::ADJUST)
    }
    pub const fn direct_surface() -> Self {
        Self::adjust(DragClaim::Direct)
    }
    pub const fn direct_slider(axis: Axis) -> Self {
        let claim = match axis { Axis::Horizontal => DragClaim::Horizontal, Axis::Vertical => DragClaim::Vertical };
        Self(Self::adjust(claim).0 | Self::TAP.0 | Self::PRESS)
    }
    pub const fn yielding_in_scroll(source: PointerSource, offers: Self) -> Option<Self> {
        if crate::allows_drag_scroll(source) { Some(Self(offers.0 | Self::NEEDS_COMPETITOR)) } else { None }
    }
    pub const fn drag_control(source: PointerSource, offers: Self) -> Option<Self> {
        if source.is_touch() { Some(offers) } else { Self::yielding_in_scroll(source, offers) }
    }
    pub const fn context_hold(source: PointerSource) -> Option<Self> {
        if crate::allows_long_press(source) { Some(Self(Self::TAP.0 | Self::HOLD.0)) } else { None }
    }
    pub const fn list_row(source: PointerSource, swipe: bool) -> Option<Self> {
        if !crate::allows_drag_scroll(source) { return None; }
        Some(Self(Self::TAP.0 | Self::HOLD.0 | if swipe { Self::HORIZONTAL_BIT } else { 0 }))
    }
    pub const fn swipe_action(source: PointerSource) -> Option<Self> {
        if crate::allows_drag_scroll(source) { Some(Self(Self::TAP.0 | Self::HORIZONTAL_BIT)) } else { None }
    }
    pub const TAP_YIELDING_DRAGS: Self = Self(Self::TAP.0 | Self::NEEDS_COMPETITOR);
    fn is_scroll_viewport(self) -> bool { self.0 & Self::SCROLL_MASK != 0 }
    fn admits_scroll(self, intent: Intent) -> bool {
        match intent {
            Intent::Drag(Axis::Horizontal) => self.0 & Self::SCROLL_H != 0,
            Intent::Drag(Axis::Vertical) => self.0 & Self::SCROLL_V != 0,
            _ => false,
        }
    }
    pub(super) fn from_declared<C: Component>(ctx: &C::EventCtx<'_>, target: &C::Target, event: &PointerEvent, declared: crate::LeafOffers, include_scroll: bool) -> Option<Self> {
        let hold = crate::allows_long_press(event.source) && C::holds_for_context(ctx, target);
        let tooltip_hold = event.source.is_touch() && !hold && C::holds_for_tooltip(ctx, target);
        let scroll = include_scroll
            .then(|| C::scroll_area(ctx, target).filter(|b| b.max_scroll_y > 0.0 && crate::allows_drag_scroll(event.source)).map(|b| Self::scroll(b.axis)))
            .flatten();
        let declared_gestures = match (declared.gestures, declared.tap) {
            (Some(g), Some(_)) => Some(g | Self::TAP),
            (g, _) => g,
        };
        let offers = match (declared_gestures, scroll) { (Some(declared), Some(scroll)) => Some(declared | scroll), (declared, scroll) => declared.or(scroll) };
        let offers = if tooltip_hold {
            let base = offers.unwrap_or(Self::TAP);
            Some(Self((base.0 & !Self::NEEDS_COMPETITOR) | Self::HOLD.0))
        } else {
            offers
        };
        offers.map(|offers| if hold { Self((offers.0 & !Self::NEEDS_COMPETITOR) | Self::HOLD_DRAG.0) } else { offers })
    }
    fn offered<C: Component>(ctx: &C::EventCtx<'_>, target: &C::Target, event: &PointerEvent, rect: Rect) -> Option<Self> {
        Self::from_declared::<C>(ctx, target, event, C::gesture_offers(ctx, target, event, rect), true)
    }
    fn offered_in_path<C: Component>(ctx: &C::EventCtx<'_>, target: &C::Target, event: &PointerEvent, rect: Rect, include_scroll: bool) -> Option<Self> {
        Self::from_declared::<C>(ctx, target, event, C::gesture_offers(ctx, target, event, rect), include_scroll)
    }
    pub(super) fn has_drag_or_scroll(self) -> bool { self.0 & (Self::DRAG_BITS | Self::SCROLL_MASK) != 0 }
    pub(super) fn yields_to_competitor(self) -> bool { self.0 & Self::NEEDS_COMPETITOR != 0 }
    fn competes_with_tap(self) -> bool { self.0 & (Self::DRAG_BITS | Self::SCROLL_MASK | Self::MULTI_TAP.0) != 0 }
    pub const fn is_direct(self) -> bool { self.0 & Self::PRESS != 0 }
    pub const fn prefers_scroll(self) -> bool { self.0 & Self::PREFER_SCROLL != 0 && self.0 & Self::DRAG_BITS != 0 }
    pub const fn admits_axis_drag(self, axis: Axis) -> bool {
        self.0 & match axis {
            Axis::Horizontal => Self::HORIZONTAL_BIT,
            Axis::Vertical => Self::VERTICAL_BIT,
        } != 0
    }
    pub(super) const fn adjusts(self) -> bool { self.0 & Self::ADJUST != 0 }
    pub const fn owns_drag(self) -> bool { self.0 & (Self::DRAG_BITS | Self::PRESS) != 0 }
    fn chords(self) -> bool { self.0 & Self::CHORDS != 0 }
    fn only_chords(self) -> Self { Self(self.0 & Self::CHORDS) }
    fn yields_to_scroll(self, intent: Intent) -> bool {
        matches!(intent, Intent::Drag(_)) && self.0 & Self::PREFER_SCROLL != 0
    }
    fn is_exit_or_hold(self) -> bool {
        self.0 & Self::PREFER_SCROLL != 0 && self.0 & Self::DRAG_BITS != 0
    }
    fn admits_local(self, intent: Intent, fingers: usize) -> bool {
        self.0 & match intent {
            Intent::Tap(1) => Self::TAP.0,
            Intent::Tap(_) => Self::MULTI_TAP.0,
            Intent::Hold if fingers == 1 => Self::HOLD.0 | Self::DRAG_AFTER_HOLD,
            Intent::Hold => Self::MULTI_HOLD.0,
            Intent::Drag(Axis::Horizontal) => Self::HORIZONTAL_BIT,
            Intent::Drag(Axis::Vertical) => Self::VERTICAL_BIT,
            Intent::Transform => Self::TRANSFORM.0,
            Intent::QuickPinch { .. } => Self::QUICK_PINCH.0,
            Intent::Scrub => Self::SCRUB.0,
        } != 0
    }
    fn admits(self, intent: Intent, fingers: usize) -> bool {
        self.admits_local(intent, fingers) || (fingers == 1 && self.admits_scroll(intent))
    }
}
impl std::ops::BitOr for GestureOffers {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) }
}

#[derive(Debug)]
pub struct ContactGesture<'a, T, K> {
    pub intent: Intent,
    pub phase: PointerPhase,
    paths: &'a [Vec<OfferedTarget<T, K>>],
    pub pair: Option<PairMotion>,
    pub policy: Policy,
    pub first: bool,
    pub now_ns: u64,
    pub device_ns: u64,
}
impl<T, K> ContactGesture<'_, T, K> {
    pub fn original_pair(&self) -> Option<[impl Iterator<Item = &T>; 2]> {
        let [first, second] = self.paths else { return None };
        Some([first, second].map(|path| path.iter().map(|((hit, _), _)| &hit.target)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectMode { None, Chord, Hold }

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChainMover { Parent, Viewport }

struct ChainMovers { first: Option<ChainMover>, last: ChainMover, parent: bool }

impl ChainMovers {
    fn moved(&mut self, mover: ChainMover) {
        self.first.get_or_insert(mover);
        self.last = mover;
        self.parent |= mover == ChainMover::Parent;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection { None, Standard, ParentChain, ViewportChain }

type ChainViewport<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, ScrollAreaKey);
type ChainParent<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, ScrollParentDecl);
type ChainWinner<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Axis);
type CaughtViewport<'a, C> = (&'a RoutedHit<<C as Component>::Target, <C as Component>::Key>, ScrollAreaKey, Axis);
type CoastingHit<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Rect, ScrollBinding, ScrollAreaKey, bool, Option<f32>);

struct PendingScrollParent<C: Component> {
    parent: ComponentHit<C>,
    parent_index: usize,
    decl: ScrollParentDecl,
    viewport: Option<ChainViewport<C>>,
}

pub(super) struct MountedDownPlan<C: Component> {
    drag_scroll_source: bool,
    directional: Option<DirectionalClaim<C>>,
    path: OfferPath<C>,
    has_scroll: bool,
    pending_parent: Option<PendingScrollParent<C>>,
    direct_press: bool,
}

pub(super) struct MountedDownInput<C: Component> {
    pub(super) leaf_offers: Option<crate::LeafOffers>,
    pub(super) plan: Option<MountedDownPlan<C>>,
    pub(super) tap_dismiss: Vec<ctk_scene::SurfaceId>,
    pub(super) join_pending: Option<(PressId, OfferPath<C>)>,
}

impl<C: Component> MountedDownPlan<C> {
    pub(super) fn has_drag_competitor(&self) -> bool {
        self.directional.is_some()
            || self.pending_parent.is_some()
            || self.has_scroll
            || self.path.iter().any(|(_, offers)| offers.has_drag_or_scroll())
    }
}

pub(super) struct ScrollChain<C: Component> {
    parent: Option<ChainParent<C>>,
    axis: Axis,
    sign: f32,
    source: PointerSource,
    viewport: Option<ChainViewport<C>>,
    last_pos: [f32; 2],
    velocity: crate::DragVelocity<1>,
    movers: ChainMovers,
}

type OfferedTarget<T, K> = ((RoutedHit<T, K>, Rect), GestureOffers);
type OfferPath<C> = Vec<OfferedTarget<<C as Component>::Target, <C as Component>::Key>>;
pub(super) struct WaitingPress<C: Component> {
    pub(super) down: PointerEvent,
    pub(super) hit: ComponentHit<C>,
}
pub(super) enum TouchDownPlan<C: Component> {
    Own,
    JoinDirect(PressId, OfferPath<C>),
    JoinPending(PressId, OfferPath<C>),
    Drain,
}
pub(super) struct MountedContacts<C: Component> {
    recognizer: Contacts,
    policy: Policy,
    pub(super) source: PointerSource,
    down: Option<PointerEvent>,
    pub(super) down_dismiss: Vec<ctk_scene::SurfaceId>,
    paths: Vec<OfferPath<C>>,
    winner: Option<(ComponentHit<C>, Intent)>,
    press: Option<(C::Key, C::Target)>,
    directional: Option<DirectionalClaim<C>>,
    directional_axes: [bool; 2],
    scroll_parent: Option<PendingScrollParent<C>>,
    scroll_chain: Option<ScrollChain<C>>,
    caught_offset: Option<f32>,
    hold_drag: bool,
    hold_context: bool,
    held: bool,
    pub(super) suppressed: bool,
    left: bool,
    tap_retired: bool,
    exit_drag_ready: bool,
    pub(super) direct: DirectMode,
    pub(super) live_adjustment: bool,
    pub(super) overlapped: bool,
    mouse_hold: bool,
}

impl<C: Component> MountedContacts<C> {
    fn new(source: PointerSource, policy: Policy) -> Self {
        Self { recognizer: Contacts::default(), policy, source, down: None, down_dismiss: Vec::new(), paths: Vec::new(),
            winner: None, press: None, directional: None, directional_axes: [false; 2], scroll_parent: None, scroll_chain: None, caught_offset: None, hold_drag: false, hold_context: false, held: false, suppressed: false, left: false, tap_retired: false, exit_drag_ready: false, direct: DirectMode::None, live_adjustment: false, overlapped: false, mouse_hold: false }
    }
    pub(super) fn owns_source(&self, key: PressId, source: PointerSource) -> bool {
        key.source.matches_continuation(source)
            || (self.source.is_touch() && source.is_touch() && self.recognizer.contact_position(contact_id(source)).is_some())
    }
    fn allows_chord_with(&self, ctx: &C::EventCtx<'_>, current: Option<&ComponentHit<C>>) -> bool {
        let Some((leaf, _)) = current else { return true };
        self.paths.first().and_then(|p| p.first()).is_none_or(|((first, _), _)| {
            C::shares_chord_target(ctx, &first.target, &leaf.target)
        })
    }
    pub(super) fn take_scroll_chain(&mut self) -> Option<ScrollChain<C>> { self.scroll_chain.take() }
    pub(super) fn is_direct(&self) -> bool { self.direct != DirectMode::None }
    fn holds_field(&self, ctx: &C::EventCtx<'_>, leaf: &RoutedHit<C::Target, C::Key>) -> bool where C::Target: PartialEq {
        !self.is_direct() && self.paths.first().and_then(|path| path.first()).is_some_and(|((h, _), _)| same_field::<C>(ctx, &h.owner, &h.target, leaf))
    }
    pub(super) fn pending_tap_contact(&self) -> Option<(C::Key, C::Target)> where C::Target: Clone {
        if self.is_direct() || self.suppressed || self.winner.is_some() || self.left || self.tap_retired
            || self.paths.len() != 1 || self.recognizer.decided().is_some()
            || matches!(self.source, PointerSource::Mouse { button } if button != crate::MouseButton::Primary)
        {
            return None;
        }
        let ((hit, _), offers) = self.paths[0].first()?;
        (offers.0 & (GestureOffers::TAP.0 | GestureOffers::NEEDS_COMPETITOR) != 0)
            .then(|| (hit.owner.clone(), hit.target.clone()))
    }
    pub(super) fn hold_after_down(event: PointerEvent, hit: ComponentHit<C>, policy: Policy, context: bool) -> Self {
        Self::observe(event, vec![(hit, if context { GestureOffers::HOLD_DRAG } else { GestureOffers::HOLD })], policy, DirectMode::Hold)
    }
    pub(super) fn decline_hold(&mut self) { self.recognizer.decline_hold(); }
    fn observe(event: PointerEvent, path: OfferPath<C>, policy: Policy, mode: DirectMode) -> Self {
        let mut group = Self::new(event.source, policy);
        group.direct = mode;
        group.live_adjustment = event.is_live_adjustment();
        group.recognizer.contact(contact_id(event.source), Phase::Down, Some(event.pos), event.device_ns, policy, true);
        group.add(event, path);
        group
    }
    fn chord_takes_over(&self, joining: &OfferPath<C>, event: &PointerEvent) -> bool where C::Target: PartialEq {
        let Some(first) = self.paths.first().filter(|_| self.recognizer.contact_position(contact_id(event.source)).is_none()) else { return false };
        let shares = |transform_only: bool| first.iter().any(|((hit, _), offers)| {
            let ok = |o: GestureOffers| if transform_only { o.admits(Intent::Transform, 2) } else { o.chords() };
            ok(*offers) && joining.iter().any(|((other, _), joined)| other == hit && ok(*joined))
        });
        if !self.is_direct() {
            if matches!(self.winner, Some((_, Intent::Transform))) { return shares(true); }
            if self.suppressed || self.winner.is_some() { return false; }
            return shares(false);
        }
        match self.recognizer.joinable_at(event.device_ns) {
            Joinable::Nothing => false,
            Joinable::AnyChord => if event.is_live_adjustment() { shares(false) } else { first.iter().any(|(_, offers)| offers.chords()) },
            Joinable::Transform => shares(true),
        }
    }
    pub(super) fn held_for_drag(&self) -> bool { self.held }
    pub(super) fn owner(&self) -> Option<C::Key> {
        self.winner
            .as_ref()
            .map(|((hit, _), _)| hit.owner.clone())
            .or_else(|| self.press.as_ref().map(|(owner, _)| owner.clone()))
            .or_else(|| {
                self.paths
                    .first()
                    .and_then(|path| path.first())
                    .map(|((hit, _), _)| hit.owner.clone())
            })
    }
    fn holds(&self) -> bool { crate::allows_long_press(self.source) || self.direct == DirectMode::Hold || self.mouse_hold }
    pub(super) fn deadline(&self) -> Option<u64> {
        if self.suppressed || self.left || self.tap_retired || self.winner.is_some() { return None; }
        let first = self.paths.first()?;
        let adjusts = self.paths.len() == 1 && first.first().is_some_and(|(_, o)| o.adjusts());
        let holders = if adjusts { &first[..1] } else { &first[..] };
        let declared_hold = (self.holds() || holders.iter().any(|(_, o)| o.0 & GestureOffers::DRAG_AFTER_HOLD != 0))
            && holders.iter().any(|(_, offers)| offers.admits(Intent::Hold, self.paths.len()));
        let silent_exit_hold = self.paths.len() == 1
            && !self.exit_drag_ready
            && first.first().is_some_and(|(_, o)| o.is_exit_or_hold());
        (declared_hold || silent_exit_hold).then(|| self.recognizer.repeat_deadline()).flatten()
    }
    fn event(&self, intent: Intent, phase: PointerPhase, first: bool, now_ns: u64, device_ns: u64) -> ContactGesture<'_, C::Target, C::Key> {
        ContactGesture { intent, phase, first, now_ns, device_ns, policy: self.policy, paths: &self.paths,
            pair: self.recognizer.pair_motion().or_else(|| self.recognizer.released_pair()) }
    }
    pub(super) fn cancel(&self, ctx: &mut C::EventCtx<'_>, entries: &mut [C], index: &HashMap<C::Key, usize>, now_ns: u64) -> Update<C::Msg> {
        if self.paths.len() > 1 && let Some(((hit, rect), intent)) = &self.winner && let Some(&i) = index.get(&hit.owner) {
            return entries[i].handle(ctx, Some(hit), *rect, ComponentInput::ContactGesture(&self.event(*intent, PointerPhase::Cancel, false, 0, 0)));
        }
        if self.down.is_some() && let Some(((hit, _), Intent::Drag(_))) = &self.winner && let Some(&i) = index.get(&hit.owner)
            && let Some(view) = entries[i].scroll_view(ctx, &hit.target)
        {
            return view.settle_stopped_overshoot(self.caught_offset, now_ns);
        }
        Update::ignored()
    }
    fn path_at(ctx: &C::EventCtx<'_>, hits: &OwnedHits<C::Target, C::Key>, scrolls: &[crate::ScrollHitOffset], event: &PointerEvent) -> OfferPath<C>
    where C::Target: Clone {
        hits.hit_path_for(event.pos, scrolls, Some(event.source)).map(|(hit, rect)| ((hit.clone(), rect),
            GestureOffers::offered::<C>(ctx, &hit.target, event, rect).unwrap_or(GestureOffers::NONE))).collect()
    }
    fn path_with_scroll_meta(
        ctx: &C::EventCtx<'_>,
        hits: &OwnedHits<C::Target, C::Key>,
        scrolls: &[crate::ScrollHitOffset],
        event: &PointerEvent,
        leaf_offers: Option<GestureOffers>,
    ) -> (OfferPath<C>, Vec<(Option<ctk_scene::ScrollId>, crate::hit::ScrollViewportMark)>)
    where C::Target: Clone {
        let mut path = Vec::new();
        let mut meta = Vec::new();
        for (i, (_, hit, rect, sid, vp)) in hits.hit_path_entries_for(event.pos, scrolls, Some(event.source)).enumerate() {
            let offers = if i == 0 && let Some(first) = leaf_offers {
                first
            } else {
                GestureOffers::offered_in_path::<C>(ctx, &hit.target, event, rect, vp.is_viewport()).unwrap_or(GestureOffers::NONE)
            };
            path.push(((hit.clone(), rect), offers));
            meta.push((sid, vp));
        }
        (path, meta)
    }
    fn add(&mut self, ev: PointerEvent, path: OfferPath<C>) {
        self.paths.push(path);
        if self.down.is_none() { self.down = Some(ev); }
    }
    pub(super) fn reconcile(&mut self, hits: &OwnedHits<C::Target, C::Key>) where C::Target: PartialEq {
        if (self.winner.is_none() || self.paths.len() > 1) && self.paths.iter().any(|path| path.iter().any(|((hit, _), _)|
            !hits.contains_owned_target(&hit.owner, &hit.target))) {
            self.suppressed = true;
            self.recognizer.cancel();
        }
    }
    fn join_reach(&self, ctx: &C::EventCtx<'_>, path: &mut OfferPath<C>, event: &PointerEvent, current: Option<&ComponentHit<C>>) where C::Target: Clone + PartialEq {
        let Some(first) = self.paths.first() else { return };
        for ((hit, rect), _) in first {
            let compatible = current.is_none_or(|(leaf, _)| C::shares_chord_target(ctx, &hit.target, &leaf.target));
            let joins = compatible && C::additional_contact_reach(ctx, &hit.target, *rect).is_some_and(|reach| reach.contains(event.pos));
            if joins && !path.iter().any(|((other, _), _)| other == hit) {
                let offers = GestureOffers::offered::<C>(ctx, &hit.target, event, *rect).unwrap_or(GestureOffers::NONE);
                path.push(((hit.clone(), *rect), offers));
            }
        }
    }
    #[allow(clippy::type_complexity)]
    fn taker(&self, intent: Intent) -> Option<((&RoutedHit<C::Target, C::Key>, Rect), GestureOffers, bool, bool)> where C::Target: Clone + PartialEq {
        let (first, fingers) = (self.paths.first()?, self.paths.len());
        let has_scroll = fingers == 1 && first.iter().any(|(_, offers)| offers.admits_scroll(intent));
        first.iter().find_map(|((hit, rect), offers)| {
            let local = offers.admits_local(intent, fingers) && !(has_scroll && !self.exit_drag_ready && offers.yields_to_scroll(intent));
            let scroll = fingers == 1 && offers.admits_scroll(intent);
            ((local || scroll) && self.paths[1..].iter()
                .all(|path| path.iter().any(|((other, _), offers)| other == hit && offers.admits_local(intent, fingers))))
                .then_some(((hit, *rect), *offers, local, scroll))
        })
    }
    fn select(&mut self, intent: Intent) -> Selection where C::Target: Clone + PartialEq {
        let Some(first) = self.paths.first() else { return Selection::None };
        let fingers = self.paths.len();
        if fingers == 1 && let Some(parent) = self.scroll_parent.as_ref().filter(|p| intent == Intent::Drag(p.decl.axis)) {
            if let Some((hit, _)) = first[..=parent.parent_index].iter().find(|(_, offers)| {
                offers.admits_local(intent, 1) && !(!self.exit_drag_ready && offers.yields_to_scroll(intent))
            }) {
                (self.hold_drag, self.winner, self.suppressed) = (false, Some((hit.clone(), intent)), false);
                return Selection::Standard;
            }
            (self.hold_drag, self.winner, self.suppressed) = (false, Some((parent.parent.clone(), intent)), false);
            return Selection::ParentChain;
        }
        let Some(((hit, rect), offers, local, scroll)) = self.taker(intent) else {
            let may_tap = intent == Intent::Transform && self.taker(Intent::Tap(fingers as u8)).is_some();
            (self.hold_drag, self.hold_context, self.winner, self.suppressed) = (false, false, None, !may_tap);
            return Selection::None;
        };
        (self.winner, self.suppressed) = (Some(((hit.clone(), rect), intent)), false);
        if !local && scroll && matches!(intent, Intent::Drag(_)) {
            (self.hold_drag, self.hold_context) = (false, false);
            return Selection::ViewportChain;
        }
        self.hold_drag = intent == Intent::Hold && offers.0 & GestureOffers::DRAG_AFTER_HOLD != 0;
        self.hold_context = intent == Intent::Hold && offers.0 & GestureOffers::HOLD.0 != 0;
        Selection::Standard
    }
}

fn same_field<C: Component>(ctx: &C::EventCtx<'_>, owner: &C::Key, target: &C::Target, leaf: &RoutedHit<C::Target, C::Key>) -> bool where C::Target: PartialEq {
    *owner == leaf.owner && C::same_adjustment_target(ctx, target, &leaf.target)
}

fn contact_id(source: PointerSource) -> u64 {
    match source { PointerSource::Touch { id } => id, _ => 0 }
}

fn assert_scroll_path_valid<C: Component>(
    ctx: &C::EventCtx<'_>,
    hits: &OwnedHits<C::Target, C::Key>,
    path: &OfferPath<C>,
    meta: &[(Option<ctk_scene::ScrollId>, crate::hit::ScrollViewportMark)],
    has_scroll: bool,
) {
    let mut seen_viewports = Vec::new();
    for (((hit, _), _), &(sid, vp)) in path.iter().zip(meta) {
        if vp.is_viewport() {
            if !has_scroll {
                debug_assert!(
                    !vp.is_overflowing(),
                    "overflowing scroll viewport bypassed drag-scroll arbitration"
                );
                debug_assert!(
                    C::scroll_area(ctx, &hit.target).is_none_or(|b| b.max_scroll_y <= 0.0),
                    "live overflowing scroll binding bypassed drag-scroll arbitration"
                );
            }
            if let Some(sid) = sid {
                seen_viewports.push(sid);
            }
        }
    }
    for &(sid, vp) in meta {
        if let Some(sid) = sid && !vp.is_viewport() && !seen_viewports.contains(&sid) {
            debug_assert!(
                !hits.has_overflowing_viewport_for(sid),
                "hit inside overflowing scroll {sid:?} lost its parent scroll viewport"
            );
        }
    }
}

struct HoldAt { now_ns: u64, device_ns: u64, pos: Option<[f32; 2]> }

fn contact_phase(phase: PointerPhase) -> Phase {
    match phase {
        PointerPhase::Down => Phase::Down, PointerPhase::Move => Phase::Move,
        PointerPhase::Up => Phase::Up, PointerPhase::Cancel | PointerPhase::Leave => Phase::Cancel,
    }
}

fn update_leaf_bounds<C: Component>(
    g: &mut MountedContacts<C>, hits_and_scrolls: Option<HitContext<'_, C>>, pos: [f32; 2],
) -> Option<Rect> where C::Target: PartialEq {
    let ((hit, stored), _) = g.paths.first_mut()?.first_mut()?;
    let (live, in_bounds) = match hits_and_scrolls {
        Some((hits, scrolls)) => match hits.target_bounds(scrolls, &hit.owner, &hit.target, *stored) {
            Some((rect, mask)) => { *stored = rect; (Some(rect), point_in_expanded_bounds(rect, mask.as_ref(), pos, g.policy.slop, hits.corner_curve())) }
            None => (None, false),
        },
        None if !stored.is_empty() => (Some(*stored), point_in_expanded_rect(*stored, pos, g.policy.slop)),
        None => (None, true),
    };
    if !in_bounds { g.left = true; }
    live
}

impl<C: Component> Components<C> {
    fn suppress_dead_target(&mut self, press: PressId, g: &mut MountedContacts<C>) where C::Target: PartialEq {
        (g.winner, g.suppressed) = (None, true);
        g.recognizer.cancel();
        self.settle_press(press, g);
    }

    pub(super) fn observe_direct_pointer(
        &mut self, ctx: &mut C::EventCtx<'_>,
        hits_and_scrolls: Option<HitContext<'_, C>>, event: &PointerEvent,
    ) -> Option<(Update<C::Msg>, CaptureTransition)> where C::Target: Clone + PartialEq {
        let phase = contact_phase(event.phase);
        if phase == Phase::Down { return None; }
        let key = event.press_id().filter(|&k| self.gestures.get(k).is_some_and(MountedContacts::is_direct))?;
        let mut g = self.gestures.take(key)?;
        let id = contact_id(event.source);
        if g.direct == DirectMode::Chord {
            let consumed = g.winner.is_some();
            g.recognizer.contact(id, phase, Some(event.pos), event.device_ns, g.policy, true);
            if g.recognizer.active() { self.gestures.insert(key, g); }
            return consumed.then_some((Update::consumed(), CaptureTransition::Unchanged));
        }
        let mut hold_out = g.winner.is_some().then_some((Update::consumed(), CaptureTransition::Unchanged));
        if hold_out.is_none() && phase != Phase::Cancel {
            update_leaf_bounds(&mut g, hits_and_scrolls, event.pos);
            if !g.left && !g.suppressed && g.deadline().is_some_and(|due| due <= event.device_ns) {
                let fired = self.trigger_hold(key, &mut g, ctx, hits_and_scrolls, HoldAt {
                    now_ns: event.now_ns, device_ns: event.device_ns, pos: Some(event.pos),
                });
                if g.winner.is_some() { hold_out = Some(fired); }
            }
        }
        let ctrl = if g.suppressed { ControlMotion::Suppressed } else if g.left || g.winner.is_some() { ControlMotion::Left } else { ControlMotion::Eligible };
        g.recognizer.contact_control(id, phase, Some(event.pos), event.device_ns, g.policy, ctrl);
        if g.recognizer.active() { self.gestures.insert(key, g); }
        hold_out
    }

    fn trigger_hold(
        &mut self, press: PressId, g: &mut MountedContacts<C>, ctx: &mut C::EventCtx<'_>,
        hits_and_scrolls: Option<HitContext<'_, C>>, at: HoldAt,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let lane = press.lane();
        let mut out = (Update::ignored(), CaptureTransition::Unchanged);
        if g.suppressed || g.left || g.tap_retired { return out; }
        let id = contact_id(g.source);
        let pos = at.pos.or_else(|| g.recognizer.contact_position(id)).unwrap_or_else(|| g.down.as_ref().map_or([0.0, 0.0], |d| d.pos));
        let leaf_exit = g.paths.len() == 1 && g.paths[0].first().is_some_and(|(_, o)| o.is_exit_or_hold());
        let has_declared_hold = g.paths.first().is_some_and(|first| first.iter().any(|(_, o)| o.admits(Intent::Hold, g.paths.len())));
        let arm_inert = |this: &mut Self, g: &mut MountedContacts<C>| {
            if let Some(((hit, _), _)) = g.paths[0].first() && !this.target_is_live(&hit.target) {
                this.suppress_dead_target(press, g);
            } else {
                g.exit_drag_ready = true;
                g.recognizer.rebase_origin(id, pos);
                g.recognizer.decline_hold();
            }
        };
        if leaf_exit && !has_declared_hold { arm_inert(self, g); return out; }
        let undecided = (g.hold_drag, g.hold_context, g.suppressed);
        if g.select(Intent::Hold) == Selection::None { g.suppressed = true; self.settle_press(press, g); return out; }
        let Some(((hit, stored_rect), _)) = g.winner.clone() else { return out };
        if !self.target_is_live(&hit.target) { self.suppress_dead_target(press, g); return out; }
        let live_rect = hits_and_scrolls.and_then(|(h, s)| h.target_bounds(s, &hit.owner, &hit.target, stored_rect)).map_or(stored_rect, |(r, _)| r);
        let mut declined = false;
        if !g.hold_drag || (g.hold_context && g.holds()) {
            let ev = g.event(Intent::Hold, PointerPhase::Move, true, at.now_ns, at.device_ns);
            let input = if g.paths.len() == 1 && let Some(down) = &g.down {
                ComponentInput::LongPress(LongPressEvent { source: g.source, press, pos, modifiers: down.modifiers, now_ns: at.now_ns })
            } else { ComponentInput::ContactGesture(&ev) };
            let update = self.route_input(&hit.owner, ctx, Some(&hit), live_rect, input);
            declined = !update.consumed && update.ops.is_empty();
            if !declined {
                self.interaction.clicks[lane.index()].clear();
                if g.is_direct() {
                    let (cancel, tr) = self.cancel_press_now(press, ctx, at.now_ns);
                    out.0.merge(cancel);
                    out.1.merge(tr);
                    g.direct = if g.hold_drag { DirectMode::None } else { DirectMode::Hold };
                }
                out.0.merge(update);
            }
            g.held = g.hold_drag && !declined;
        } else if g.hold_drag && !g.hold_context {
            self.interaction.clicks[lane.index()].clear();
            g.held = true;
        }
        if declined {
            g.winner = None;
            (g.hold_drag, g.hold_context, g.suppressed) = undecided;
            if leaf_exit { arm_inert(self, g); } else { g.recognizer.decline_hold(); }
        } else {
            g.recognizer.advance(at.device_ns);
            if g.hold_drag && g.paths.len() == 1 { g.recognizer.rebase_origin(id, pos); }
            self.settle_press(press, g);
        }
        out
    }

    pub(crate) fn tick_gesture_press(&mut self, press: PressId, ctx: &mut C::EventCtx<'_>, now_ns: u64) -> Option<GestureTick<C::Msg>>
    where C::Target: Clone + PartialEq {
        let mut g = self.gestures.take(press)?;
        let source = g.source;
        let fired = g.deadline().is_some_and(|due| now_ns >= due).then(|| {
            let (update, transition) = self.trigger_hold(press, &mut g, ctx, None, HoldAt { now_ns, device_ns: now_ns, pos: None });
            GestureTick { source, update, transition }
        });
        self.gestures.insert(press, g);
        self.sync_contact(press);
        fired
    }

    pub(crate) fn tick_gesture(&mut self, ctx: &mut C::EventCtx<'_>, now_ns: u64) -> Vec<GestureTick<C::Msg>>
    where C::Target: Clone + PartialEq {
        if self.gestures.is_empty() { return Vec::new(); }
        let mut presses = std::mem::take(&mut self.scratch_presses);
        presses.clear();
        presses.extend(self.gestures.iter().map(|(press, _)| press));
        let fired = presses.iter().copied().filter_map(|press| self.tick_gesture_press(press, ctx, now_ns)).collect();
        self.scratch_presses = presses;
        fired
    }

    fn target_held_by_other(&self, ctx: &C::EventCtx<'_>, source: PointerSource, leaf: &RoutedHit<C::Target, C::Key>) -> bool
    where C::Target: PartialEq {
        self.dispatcher.captured_presses().any(|(p, _)| {
            !p.source.matches_continuation(source) && self.interaction.pressed_of(p).is_some_and(|(k, t)| same_field::<C>(ctx, k, t, leaf))
        }) || self.gestures.iter().any(|(p, g)| !g.owns_source(p, source) && g.holds_field(ctx, leaf))
    }

    pub(super) fn touches_ended_by_paired_pen(&self, ctx: &C::EventCtx<'_>, pen_leaf: Option<&RoutedHit<C::Target, C::Key>>) -> Vec<PressId> where C::Target: PartialEq {
        let rests_on_field = |g: &MountedContacts<C>| g.winner.is_none() && pen_leaf.is_some_and(|leaf| g.holds_field(ctx, leaf));
        let waits_on_field = |w: &WaitingPress<C>| pen_leaf.is_some_and(|leaf| same_field::<C>(ctx, &w.hit.0.owner, &w.hit.0.target, leaf));
        let gestures = self.gestures.iter()
            .filter(|(p, g)| p.lane() == ContactLane::Touch && (g.scroll_chain.is_some() || rests_on_field(g)))
            .map(|(p, _)| p);
        gestures.chain(self.waiting.iter().filter(|(_, w)| waits_on_field(w)).map(|(p, _)| p)).collect()
    }

    pub(super) fn decide_touch_down(
        &self, ctx: &C::EventCtx<'_>, (hits, scrolls): HitContext<'_, C>, event: &PointerEvent, current: Option<&ComponentHit<C>>,
    ) -> TouchDownPlan<C> where C::Target: Clone + PartialEq {
        let live = event.is_live_adjustment();
        let mut matched: Option<(PressId, bool, OfferPath<C>)> = None;
        for (g_press, g) in self.gestures.iter().filter(|(k, g)| {
            k.lane() == ContactLane::Touch && (g.direct == DirectMode::Chord || (live && !g.is_direct()))
        }) {
            if !g.allows_chord_with(ctx, current) { continue; }
            let mut path = MountedContacts::<C>::path_at(ctx, hits, scrolls, event);
            g.join_reach(ctx, &mut path, event, current);
            if !g.chord_takes_over(&path, event) { continue; }
            if matched.is_some() { return TouchDownPlan::Drain; }
            matched = Some((g_press, g.direct == DirectMode::Chord, path));
        }
        if let Some((press, direct, path)) = matched {
            return if direct { TouchDownPlan::JoinDirect(press, path) } else { TouchDownPlan::JoinPending(press, path) };
        }
        if live && let Some((leaf, _)) = current && self.target_held_by_other(ctx, event.source, leaf) {
            return TouchDownPlan::Drain;
        }
        TouchDownPlan::Own
    }

    #[allow(clippy::too_many_arguments)]
    fn press_directly(
        &mut self, press: PressId, ctx: &mut C::EventCtx<'_>, hits_and_scrolls: HitContext<'_, C>,
        mut path: OfferPath<C>, event: PointerEvent, current: Option<ComponentHit<C>>,
        tap_dismiss: Vec<ctk_scene::SurfaceId>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let down = event.with_phase(PointerPhase::Down).with_press_id(Some(press));
        let routed = self.route_pointer_tracked(ctx, Some(hits_and_scrolls), event.with_press_id(Some(press)), current, tap_dismiss);
        for (_, offers) in &mut path { *offers = offers.only_chords(); }
        self.gestures.insert(press, MountedContacts::observe(down, path, self.gesture_policy, DirectMode::Chord));
        routed
    }

    pub(super) fn take_over_as_chord(&mut self, press: PressId, ctx: &mut C::EventCtx<'_>, path: OfferPath<C>, event: PointerEvent,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let Some(mut group) = self.gestures.take(press) else { return (Update::ignored(), CaptureTransition::Unchanged) };
        self.intentional_cancel = Some(press);
        let (cancelled, transition) = self.cancel_press_now(press, ctx, event.now_ns);
        self.interaction.clicks[press.lane().index()].clear();
        group.direct = DirectMode::None;
        group.recognizer.contact(contact_id(event.source), Phase::Down, Some(event.pos), event.device_ns, group.policy, true);
        group.add(event, path);
        self.gestures.insert(press, group);
        let mut out = Update::consumed();
        out.merge(cancelled);
        (out, transition)
    }

    fn settle_press(&mut self, press: PressId, g: &mut MountedContacts<C>) where C::Target: PartialEq {
        if let Some(target) = g.press.take() && self.interaction.pressed_of(press) == Some(&target) {
            self.interaction.take_pressed(press);
        }
    }

    fn caption_handoff(&mut self, ctx: &mut C::EventCtx<'_>, hits: &OwnedHits<C::Target, C::Key>, press: PressId,
        event: &PointerEvent, current: Option<&ComponentHit<C>>, ordinary: Option<GestureOffers>,
    ) -> Option<(Update<C::Msg>, CaptureTransition)> where C::Target: Clone + PartialEq {
        let lane = press.lane();
        match event.phase {
            PointerPhase::Down => {
                self.captions.retain(|id, _| id.lane() != lane);
                if let Some(handle) = current.filter(|_| !event.source.is_touch() && !self.dispatcher.has_lane_capture(lane) && hits.caption_beneath(event.pos))
                    .map(|(leaf, rect)| {
                        let declared = ordinary.unwrap_or(GestureOffers::NONE);
                        let directional = C::directional_claim(ctx, leaf, *rect, event).map_or(GestureOffers::NONE, |claim| {
                            match claim.axes {
                                [true, true] => GestureOffers::drag(DragClaim::Both),
                                [true, false] => GestureOffers::drag(DragClaim::Horizontal),
                                [false, true] => GestureOffers::drag(DragClaim::Vertical),
                                [false, false] => GestureOffers::NONE,
                            }
                        });
                        CaptionHandle { origin: event.pos, grant: event.take_press_grant(), claims: declared | directional | C::drag_claims(ctx, &leaf.target) }
                    })
                {
                    self.captions.insert(press, handle);
                }
                None
            }
            PointerPhase::Move => {
                if !self.captions.get(press).is_some_and(|handle| event.moved_past(handle.origin)) { return None; }
                let handle = self.captions.take(press)?;
                let delta = [event.pos[0] - handle.origin[0], event.pos[1] - handle.origin[1]];
                let axis = if delta[0].abs() >= delta[1].abs() { Axis::Horizontal } else { Axis::Vertical };
                if handle.claims.admits(Intent::Drag(axis), 1) { return None; }
                let grant = handle.grant?;
                self.interaction.clicks[lane.index()].clear();
                let mut out = Update::consumed();
                if let Some(mut group) = self.gestures.take(press) {
                    out.merge(group.cancel(ctx, &mut self.entries, &self.index, event.now_ns));
                    self.settle_press(press, &mut group);
                }
                let (cancel, change) = if self.dispatcher.has_press_capture(press) {
                    self.cancel_press_now(press, ctx, event.now_ns)
                } else {
                    (Update::ignored(), CaptureTransition::Unchanged)
                };
                out.merge(cancel);
                Some((out.with_menu_dismissal().with_window_command(crate::WindowCommand::StartMove(grant)), change))
            }
            _ => {
                self.captions.take(press);
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn discover_scroll_parent(
        &mut self, ctx: &mut C::EventCtx<'_>, path: &OfferPath<C>,
        meta: &[(Option<ctk_scene::ScrollId>, crate::hit::ScrollViewportMark)],
        leaf: (&RoutedHit<C::Target, C::Key>, Rect, crate::LeafOffers),
        event: &PointerEvent, drag_scroll_source: bool,
        caught_viewport: Option<CaughtViewport<'_, C>>,
    ) -> Option<PendingScrollParent<C>> where C::Target: Clone + PartialEq {
        let min_idx = caught_viewport.and_then(|(vp_hit, _, _)| {
            path.iter().zip(meta).position(|(((h, _), _), &(_, vp))| vp.is_viewport() && h == vp_hit)
                .or_else(|| path.iter().position(|((h, _), _)| h == vp_hit))
        }).map_or(0, |idx| idx + 1);
        path.iter().enumerate().zip(meta).skip(min_idx).find_map(|((i, (hit, _)), &(_, vp))| {
            if vp.is_viewport() { return None; }
            let decl = C::scroll_parent(ctx, &hit.0.target)?;
            if caught_viewport.is_some_and(|(_, _, axis)| decl.axis != axis)
                || !C::admits_scroll_parent(ctx, &hit.0, leaf.0, leaf.1, leaf.2, event, decl)
            { return None; }
            let viewport = if let Some((vp_hit, vp_key, _)) = caught_viewport {
                Some((vp_hit.clone(), vp_key))
            } else if drag_scroll_source {
                path[..=i].iter().zip(&meta[..=i]).find_map(|(((vhit, _), _), &(_, vvp))| {
                    let b = vvp.is_viewport().then(|| C::scroll_area(ctx, &vhit.target))??;
                    if b.axis != decl.axis || b.max_scroll_y <= 0.0 { return None; }
                    let key = self.entries[*self.index.get(&vhit.owner)?].scroll_view(ctx, &vhit.target)?.key();
                    Some((vhit.clone(), key))
                })
            } else { None };
            Some(PendingScrollParent { parent: hit.clone(), parent_index: i, decl, viewport })
        })
    }

    pub(super) fn catch_coasting_scroll(
        &mut self,
        ctx: &mut C::EventCtx<'_>,
        hits: &OwnedHits<C::Target, C::Key>,
        scrolls: &[crate::ScrollHitOffset],
        pending_event: &mut Option<PointerEvent>,
        passthrough_stop: &mut Update<C::Msg>,
    ) -> Option<(Update<C::Msg>, CaptureTransition)>
    where
        C::Target: Clone + PartialEq,
    {
        let event = pending_event.as_ref()?;
        let lane = ContactLane::of(event.source);
        if event.phase != PointerPhase::Down
            || self.gestures.any_lane(lane)
            || self.dispatcher.has_lane_capture(lane)
        {
            return None;
        }
        let drag_scroll = crate::allows_drag_scroll(event.source);
        let mut coasting: Vec<CoastingHit<C>> = Vec::new();
        let mut has_raw_parent = false;
        for (_, hit, rect, _, vp) in hits.hit_path_entries_for(event.pos, scrolls, Some(event.source)) {
            if !vp.is_viewport() && C::scroll_parent(ctx, &hit.target).is_some() {
                has_raw_parent = true;
            }
            if !self.target_is_live(&hit.target) { continue; }
            let Some(binding) = C::scroll_area(ctx, &hit.target).filter(|b| b.max_scroll_y > 0.0) else { continue };
            let Some(hit_scroll) = scrolls.iter().find(|s| s.scroll_id == binding.scroll_id && s.coasting) else { continue };
            let Some(&idx) = self.index.get(&hit.owner) else { continue };
            let Some(view) = self.entries[idx].scroll_view(ctx, &hit.target) else { continue };
            let key = view.key();
            if let Some(existing) = coasting.iter_mut().find(|(_, _, _, k, _, _)| *k == key) {
                if vp.is_viewport() || !existing.4 {
                    *existing = (hit.clone(), rect, binding, key, vp.is_viewport(), hit_scroll.offset_y);
                }
            } else {
                coasting.push((hit.clone(), rect, binding, key, vp.is_viewport(), hit_scroll.offset_y));
            }
        }
        if coasting.is_empty() { return None; }
        if !drag_scroll {
            for (hit, _, binding, _, _, presented_y) in &coasting {
                if let Some(&idx) = self.index.get(&hit.owner)
                    && let Some(view) = self.entries[idx].scroll_view(ctx, &hit.target)
                {
                    view.refresh_binding(*binding);
                    passthrough_stop.merge(view.stop_coasting_at(*presented_y, binding.max_scroll_y));
                    if view.has_overshoot() {
                        passthrough_stop.merge(view.settle_stopped_overshoot(*presented_y, event.now_ns));
                    }
                }
            }
            return None;
        }
        let event = pending_event.take()?;
        let mut stopped = Update::consumed();
        for (i, (hit, _, binding, _, _, presented_y)) in coasting.iter().enumerate() {
            if let Some(&idx) = self.index.get(&hit.owner)
                && let Some(view) = self.entries[idx].scroll_view(ctx, &hit.target)
            {
                view.refresh_binding(*binding);
                stopped.merge(view.stop_coasting_at(*presented_y, binding.max_scroll_y));
                if i > 0 && view.has_overshoot() {
                    stopped.merge(view.settle_stopped_overshoot(*presented_y, event.now_ns));
                }
            }
        }
        let (inner_hit, inner_rect, inner_binding, inner_key, _, inner_offset) = coasting.remove(0);
        let pending_parent = has_raw_parent.then(|| {
            let (path, meta) = MountedContacts::<C>::path_with_scroll_meta(ctx, hits, scrolls, &event, None);
            let vp_offers = C::gesture_offers(ctx, &inner_hit.target, &event, inner_rect);
            self.discover_scroll_parent(
                ctx, &path, &meta, (&inner_hit, inner_rect, vp_offers), &event, true,
                Some((&inner_hit, inner_key, inner_binding.axis)),
            )
        }).flatten();
        let press = event.press_or_alloc();
        self.interaction.clicks[lane.index()].clear();
        self.interaction.clear_drained_lane(lane);
        self.captions.take(press);
        let mut group = MountedContacts::new(event.source, self.gesture_policy);
        group.winner = Some(((inner_hit.clone(), inner_rect), Intent::Drag(inner_binding.axis)));
        group.scroll_parent = pending_parent;
        group.caught_offset = inner_offset;
        group.recognizer.contact(contact_id(event.source), Phase::Down, Some(event.pos), event.device_ns, group.policy, true);
        group.add(event, vec![((inner_hit, inner_rect), GestureOffers::scroll(inner_binding.axis))]);
        self.gestures.insert(press, group);
        Some((stopped, CaptureTransition::Unchanged))
    }

    fn chain_viewport_view<'a, 'b>(
        &'a mut self,
        ctx: &'a mut C::EventCtx<'b>,
        vp_hit: &RoutedHit<C::Target, C::Key>,
        vp_key: ScrollAreaKey,
    ) -> Option<&'a mut crate::ScrollView> {
        let &idx = self.index.get(&vp_hit.owner)?;
        self.entries[idx].scroll_view(ctx, &vp_hit.target).filter(|v| v.key() == vp_key)
    }

    fn scroll_chain_busy(&self, parent: Option<&RoutedHit<C::Target, C::Key>>, viewport: Option<(&C::Key, ScrollAreaKey)>) -> bool
    where C::Target: PartialEq {
        self.gestures.values().any(|g| g.scroll_chain.as_ref().is_some_and(|c| {
            parent.is_some_and(|p| c.parent.as_ref().is_some_and(|(h, _)| h == p))
                || viewport.is_some_and(|(owner, vk)| c.viewport.as_ref().is_some_and(|(h, k)| h.owner == *owner && *k == vk))
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_scroll_chain(
        &mut self,
        press: PressId,
        pending: Option<PendingScrollParent<C>>,
        winner: Option<ChainWinner<C>>,
        caught_offset: Option<f32>,
        down: &PointerEvent,
        win_now_ns: u64,
        ctx: &mut C::EventCtx<'_>,
    ) -> Option<(ScrollChain<C>, Update<C::Msg>, CaptureTransition)>
    where C::Target: PartialEq {
        let (parent, axis, sign, owner, viewport, last_mover) = if let Some(p) = pending {
            if self.scroll_chain_busy(Some(&p.parent.0), p.viewport.as_ref().map(|(h, k)| (&h.owner, *k))) { return None; }
            let stamped = down.with_phase(down.phase).with_press_id(Some(press)).with_presses(self.dispatcher.presses());
            if !self.target_is_live(&p.parent.0.target)
                || C::scroll_parent(ctx, &p.parent.0.target) != Some(p.decl)
                || !self.index.get(&p.parent.0.owner).copied().and_then(|idx| {
                    self.entries[idx].with_scroll_parent(ctx, &p.parent.0.target, |sp| {
                        sp.begin_chain(&stamped, win_now_ns)
                    })
                }).unwrap_or(false)
            { return None; }
            let owner = p.parent.0.owner.clone();
            (Some((p.parent.0, p.decl)), p.decl.axis, p.decl.sign, owner, p.viewport, ChainMover::Parent)
        } else {
            let (vp_hit, axis) = winner?;
            if !self.target_is_live(&vp_hit.target)
                || C::scroll_area(ctx, &vp_hit.target).is_none_or(|b| b.axis != axis || b.max_scroll_y <= 0.0)
            { return None; }
            let &idx = self.index.get(&vp_hit.owner)?;
            let Some(view) = self.entries[idx].scroll_view(ctx, &vp_hit.target) else {
                debug_assert!(false, "winning scroll gesture has no ScrollView");
                return None;
            };
            let (owner, key) = (vp_hit.owner.clone(), view.key());
            if view.has_chain_drag() || self.scroll_chain_busy(None, Some((&owner, key))) { return None; }
            (None, axis, -1.0, owner, Some((vp_hit, key)), ChainMover::Viewport)
        };
        let mut out = Update::consumed();
        if let Some((ref vp_hit, vp_key)) = viewport
            && let Some(binding) = C::scroll_area(ctx, &vp_hit.target).filter(|b| b.axis == axis)
            && let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key)
        {
            out.merge(view.begin_chain_scroll(binding, caught_offset));
        }
        let transition = self.dispatcher.start_capture(press, owner, down);
        let chain = ScrollChain {
            parent, axis, sign, source: down.source, viewport, last_pos: down.pos,
            velocity: crate::DragVelocity::start([sign * axis.along(down.pos)], down.device_ns),
            movers: ChainMovers { first: None, last: last_mover, parent: false },
        };
        Some((chain, out, transition))
    }

    fn step_scroll_chain(
        &mut self,
        chain: &mut ScrollChain<C>,
        ctx: &mut C::EventCtx<'_>,
        pos: [f32; 2],
        device_ns: u64,
        now_ns: u64,
    ) -> Update<C::Msg> {
        let delta = [pos[0] - chain.last_pos[0], pos[1] - chain.last_pos[1]];
        let d = chain.sign * chain.axis.along(delta);
        chain.last_pos = pos;
        chain.velocity.move_to([chain.sign * chain.axis.along(pos)], device_ns);
        let mut out = Update::consumed();
        if d.abs() <= 1e-4 { return out; }
        let parent_ref = chain.parent.as_ref().and_then(|(hit, _)| Some((self.index.get(&hit.owner).copied()?, hit)));
        let (pre_used, unbuilt_growth) = match parent_ref {
            Some((idx, parent_hit)) => self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| {
                let step = parent.pre_scroll(chain.source, d, device_ns, now_ns);
                (step, parent.unbuilt_extent_growth(now_ns))
            }).map_or((0.0, 0.0), |(step, growth)| {
                out.merge(step.update);
                (step.used, growth)
            }),
            None => (0.0, 0.0),
        };
        if pre_used.abs() > 1e-4 { chain.movers.moved(ChainMover::Parent); }
        let rem = d - pre_used;
        let mut vp_used_d = 0.0;
        let mut has_overflowing_vp = false;
        let edges = match &chain.parent {
            None => crate::ScrollEdgeMode::Both,
            Some((_, decl)) if decl.sign > 0.0 => crate::ScrollEdgeMode::LockMax,
            Some(_) => crate::ScrollEdgeMode::LockMin,
        };
        if let Some((ref vp_hit, vp_key)) = chain.viewport
            && let Some(binding) = C::scroll_area(ctx, &vp_hit.target).filter(|b| b.axis == chain.axis)
        {
            let effective_max = (binding.max_scroll_y - unbuilt_growth).max(0.0);
            has_overflowing_vp = effective_max > 0.5;
            if rem.abs() > 1e-4 && has_overflowing_vp
                && let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key)
            {
                view.refresh_binding(binding);
                let scroll_delta = -chain.sign * rem;
                let (used_scroll, vp_upd) = view.consume_delta(scroll_delta, effective_max, edges);
                out.merge(vp_upd);
                vp_used_d = -chain.sign * used_scroll;
                if vp_used_d.abs() > 1e-4 {
                    chain.movers.moved(ChainMover::Viewport);
                }
            }
        }
        let rest = rem - vp_used_d;
        if rest.abs() > 1e-4
            && let Some((idx, parent_hit)) = parent_ref
            && let Some(step) = self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| {
                parent.post_scroll(chain.source, rest, !has_overflowing_vp, device_ns, now_ns)
            })
        {
            out.merge(step.update);
            if step.used.abs() > 1e-4 { chain.movers.moved(ChainMover::Parent); }
        }
        out
    }

    fn release_scroll_chain(
        &mut self,
        chain: ScrollChain<C>,
        ctx: &mut C::EventCtx<'_>,
        device_ns: u64,
        now_ns: u64,
    ) -> Update<C::Msg> {
        let handoff = chain.velocity.release(None, [0.0], device_ns, now_ns);
        let parent_ref = chain.parent.as_ref().and_then(|(hit, _)| Some((self.index.get(&hit.owner).copied()?, hit)));
        let (is_full, unbuilt_growth) = match parent_ref {
            Some((idx, parent_hit)) => self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| {
                (parent.is_full(now_ns), parent.unbuilt_extent_growth(now_ns))
            }).unwrap_or((false, 0.0)),
            None => (true, 0.0),
        };
        let live_vp = chain.viewport.as_ref().and_then(|(vp_hit, vp_key)| {
            let binding = C::scroll_area(ctx, &vp_hit.target).filter(|b| b.axis == chain.axis)?;
            let effective_max = (binding.max_scroll_y - unbuilt_growth).max(0.0);
            Some((vp_hit, *vp_key, binding, effective_max))
        });
        let mut out = Update::consumed();
        let began_by_scrolling = chain.movers.first == Some(ChainMover::Viewport);
        if chain.movers.last == ChainMover::Viewport
            && let Some((vp_hit, vp_key, binding, effective_max)) = live_vp.filter(|(_, _, _, max)| *max > 0.5)
        {
            let at_rest = crate::ReleaseHandoff { velocity: [0.0; 2], ..handoff };
            if let Some((idx, parent_hit)) = parent_ref
                && let Some(upd) = self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| {
                    if is_full { parent.finish_at_full(chain.source, now_ns) } else if !chain.movers.parent { parent.cancel(chain.source, now_ns) } else { parent.release(chain.source, at_rest, began_by_scrolling, now_ns) }
                })
            {
                out.merge(upd);
            }
            if let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key) {
                out.merge(view.release_chain_fling(binding, -chain.sign * handoff.velocity[0], effective_max, handoff.start_ns, now_ns));
            }
            return out;
        }
        if let Some((idx, parent_hit)) = parent_ref
            && let Some(upd) = self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| parent.release(chain.source, handoff, began_by_scrolling, now_ns))
        {
            out.merge(upd);
        }
        if let Some((ref vp_hit, vp_key)) = chain.viewport {
            if live_vp.is_some() {
                if let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key) {
                    out.merge(view.finish_chain_at_rest());
                }
            } else if let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key) {
                out.merge(view.cancel_chain_scroll(now_ns));
            }
        }
        out
    }

    pub(super) fn cancel_scroll_chain(&mut self, chain: ScrollChain<C>, ctx: &mut C::EventCtx<'_>, now_ns: u64) -> Update<C::Msg> {
        let mut out = Update::ignored();
        if let Some((ref parent_hit, _)) = chain.parent
            && let Some(&idx) = self.index.get(&parent_hit.owner)
            && let Some(upd) = self.entries[idx].with_scroll_parent(ctx, &parent_hit.target, |parent| parent.cancel(chain.source, now_ns))
        {
            out.merge(upd);
        }
        if let Some((ref vp_hit, vp_key)) = chain.viewport
            && let Some(view) = self.chain_viewport_view(ctx, vp_hit, vp_key)
        {
            out.merge(view.cancel_chain_scroll(now_ns));
        }
        out
    }

    pub(super) fn plan_mounted_down(
        &mut self, ctx: &mut C::EventCtx<'_>, (hits, scrolls): HitContext<'_, C>,
        event: &PointerEvent, (leaf, rect): (&RoutedHit<C::Target, C::Key>, Rect),
        raw_leaf_offers: crate::LeafOffers, ordinary: Option<GestureOffers>,
    ) -> MountedDownPlan<C> where C::Target: Clone + PartialEq {
        let drag_scroll_source = crate::allows_drag_scroll(event.source);
        let directional = C::directional_claim(ctx, leaf, rect, event);
        let has_raw_parent = hits.hit_path_entries_for(event.pos, scrolls, Some(event.source))
            .any(|(_, hit, _, _, vp)| !vp.is_viewport() && C::scroll_parent(ctx, &hit.target).is_some());
        let (mut path, meta) = if directional.is_some() || ordinary.is_some() || drag_scroll_source || has_raw_parent {
            MountedContacts::<C>::path_with_scroll_meta(ctx, hits, scrolls, event, Some(ordinary.unwrap_or(GestureOffers::NONE)))
        } else {
            (Vec::new(), Vec::new())
        };
        let has_scroll = drag_scroll_source && path.iter().any(|(_, offers)| offers.is_scroll_viewport());
        let direct_press = directional.is_none() && ordinary.is_some_and(GestureOffers::is_direct);
        if !direct_press && cfg!(debug_assertions) && drag_scroll_source {
            assert_scroll_path_valid::<C>(ctx, hits, &path, &meta, has_scroll);
        }
        let pending_parent = (!direct_press && has_raw_parent).then(|| {
            self.discover_scroll_parent(ctx, &path, &meta, (leaf, rect, raw_leaf_offers), event, drag_scroll_source, None)
        }).flatten();
        if !direct_press && ordinary.is_none() && let Some(first) = path.first_mut() {
            first.1 = if !has_scroll && pending_parent.is_none() && C::container_handle(ctx, &leaf.target).is_some() {
                GestureOffers::TAP | GestureOffers::drag(DragClaim::Both)
            } else {
                GestureOffers::TAP
            };
        }
        MountedDownPlan { drag_scroll_source, directional, path, has_scroll, pending_parent, direct_press }
    }

    pub(super) fn route_mounted_pointer_inner(
        &mut self,
        ctx: &mut C::EventCtx<'_>,
        (hits, scrolls): HitContext<'_, C>,
        mut event: PointerEvent,
        current: Option<ComponentHit<C>>,
        down: MountedDownInput<C>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let MountedDownInput { leaf_offers, plan: down_plan, tap_dismiss, join_pending } = down;
        let lane = ContactLane::of(event.source);
        let press = event.press_id();
        let ordinary = current.as_ref().zip(leaf_offers)
            .and_then(|((leaf, _), declared)| GestureOffers::from_declared::<C>(ctx, &leaf.target, &event, declared, true));
        if join_pending.is_none()
            && let Some(press) = press
            && let Some(handoff) = self.caption_handoff(ctx, hits, press, &event, current.as_ref(), ordinary)
        {
            return handoff;
        }
        let phase = contact_phase(event.phase);
        let live_adjustment = event.is_live_adjustment();
        let own_direct = self.gestures.iter().any(|(k, g)| g.is_direct() && g.owns_source(k, event.source));
        if join_pending.is_none() && (own_direct || (phase == Phase::Down && !live_adjustment && self.gestures.iter().any(|(k, g)| g.is_direct() && k.lane() == lane))) {
            return self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, tap_dismiss);
        }
        let id = contact_id(event.source);
        let (existing_pending, mut down_path) = match join_pending {
            Some((g_press, path)) => (Some(g_press), Some(path)),
            None if phase == Phase::Down => (
                (!live_adjustment).then(|| self.gestures.iter().find_map(|(k, g)| (!g.is_direct() && k.lane() == lane).then_some(k))).flatten(),
                None,
            ),
            None => (
                self.gestures.iter().find_map(|(k, g)| (!g.is_direct() && g.owns_source(k, event.source)).then_some(k)),
                None,
            ),
        };
        let g_press = match existing_pending {
            Some(existing) => existing,
            None => {
                if event.source.is_secondary() {
                    return self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, tap_dismiss);
                }
                let can_start_down = !self.dispatcher.has_lane_capture(lane)
                    || (live_adjustment && self.dispatcher.allows_concurrent_touch(event.source));
                let Some((leaf, rect)) = current.as_ref().filter(|_| phase == Phase::Down && can_start_down) else {
                    return self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, tap_dismiss);
                };
                let press = press.unwrap_or_else(|| event.press_or_alloc());
                let raw_leaf_offers = leaf_offers.unwrap_or_default();
                let plan = down_plan.unwrap_or_else(|| self.plan_mounted_down(ctx, (hits, scrolls), &event, (leaf, *rect), raw_leaf_offers, ordinary));
                if plan.direct_press {
                    return self.press_directly(press, ctx, (hits, scrolls), plan.path, event, current, tap_dismiss);
                }
                let MountedDownPlan { drag_scroll_source, directional, path, has_scroll, pending_parent, .. } = plan;
                if directional.is_none() && ordinary.is_none() && !has_scroll && pending_parent.is_none() {
                    return self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, tap_dismiss);
                }
                let has_competitor = directional.is_some()
                    || pending_parent.is_some()
                    || path.first().is_some_and(|(_, offers)| offers.0 & (GestureOffers::SCROLL_MASK | GestureOffers::MULTI_TAP.0 | GestureOffers::HOLD.0 | GestureOffers::DRAG_AFTER_HOLD) != 0)
                    || path.iter().skip(1).any(|(_, offers)| offers.competes_with_tap());
                if path.first().is_some_and(|(_, offers)| offers.0 & GestureOffers::NEEDS_COMPETITOR != 0) && !has_competitor {
                    return self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, tap_dismiss);
                }
                let mut group = MountedContacts::new(event.source, self.gesture_policy);
                group.live_adjustment = live_adjustment;
                group.down_dismiss = tap_dismiss;
                group.mouse_hold = C::holds_from_mouse(ctx, &leaf.target);
                group.directional_axes = directional.as_ref().map_or([false; 2], |claim| claim.axes);
                group.directional = directional;
                group.scroll_parent = pending_parent;
                let overlapped = self.dispatcher.has_capture() || !self.gestures.is_empty();
                group.overlapped = overlapped;
                if overlapped {
                    for (_, existing) in self.gestures.iter_mut() { existing.overlapped = true; }
                }
                let scrolls_any = group.scroll_parent.is_some()
                    || (drag_scroll_source && path.iter().any(|(_, offers)| offers.0 & (GestureOffers::SCROLL_MASK | GestureOffers::PREFER_SCROLL) != 0));
                if path.first().is_some_and(|(_, offers)| (offers.0 & GestureOffers::NEEDS_COMPETITOR != 0 && offers.0 & GestureOffers::DRAG_BITS == 0) || (offers.0 & GestureOffers::TAP.0 != 0 && !scrolls_any)) {
                    group.press = Some((leaf.owner.clone(), leaf.target.clone()));
                    self.interaction.set_pressed(press, group.press.clone());
                }
                down_path = Some(path);
                self.gestures.insert(press, group);
                press
            }
        };
        let mut g = self.gestures.take(g_press).unwrap();
        if !(event.source == g.source || (event.source.is_touch() && g.source.is_touch())) {
            self.gestures.insert(g_press, g);
            return (Update::ignored(), CaptureTransition::Unchanged);
        }
        if phase == Phase::Down {
            let transform_winner = matches!(g.winner, Some((_, Intent::Transform)));
            if (g.winner.is_some() && !(transform_winner && event.source.is_touch()))
                || (g.down.is_some() && !event.source.is_touch())
            {
                self.gestures.insert(g_press, g);
                return (Update::consumed(), CaptureTransition::Unchanged);
            }
            let mut path = down_path.unwrap_or_else(|| MountedContacts::<C>::path_at(ctx, hits, scrolls, &event));
            if event.source.is_touch() { g.join_reach(ctx, &mut path, &event, current.as_ref()); }
            if g.directional.is_some() && matches!(g.recognizer.decided(), Some(Intent::Drag(_))) {
                g.suppressed = true;
            }
            let eligible = !g.suppressed && (transform_winner || !g.recognizer.lifting());
            g.recognizer.contact(id, phase, Some(event.pos), event.device_ns, g.policy, eligible);
            let mut out = Update::consumed();
            if transform_winner && g.recognizer.motion_withdrawn() {
                out.merge(g.cancel(ctx, &mut self.entries, &self.index, event.now_ns));
                g.winner = None;
            }
            g.add(event, path);
            self.gestures.insert(g_press, g);
            self.sync_contact(g_press);
            return (out, CaptureTransition::Unchanged);
        }
        if g.recognizer.contact_position(id).is_none() {
            self.gestures.insert(g_press, g);
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        if let Some(mut chain) = g.scroll_chain.take() {
            self.interaction.clicks[lane.index()].clear();
            let still_valid = match &chain.parent {
                Some((parent_hit, decl)) => {
                    self.target_is_live(&parent_hit.target)
                        && C::scroll_parent(ctx, &parent_hit.target) == Some(*decl)
                }
                None => chain.viewport.as_ref().is_some_and(|(vp_hit, vp_key)| {
                    self.target_is_live(&vp_hit.target)
                        && C::scroll_area(ctx, &vp_hit.target).is_some_and(|b| b.axis == chain.axis)
                        && self.index.get(&vp_hit.owner).is_some_and(|&idx| {
                            self.entries[idx].scroll_view(ctx, &vp_hit.target).is_some_and(|v| v.key() == *vp_key && v.has_chain_drag())
                        })
                }),
            };
            if !still_valid || phase == Phase::Cancel {
                let mut upd = self.cancel_scroll_chain(chain, ctx, event.now_ns);
                upd.consumed = true;
                let tr = self.dispatcher.release_capture(g_press, true);
                self.settle_press(g_press, &mut g);
                return (upd, tr);
            }
            if phase == Phase::Move {
                self.dispatcher.update_capture(g_press, &event);
                let upd = self.step_scroll_chain(&mut chain, ctx, event.pos, event.device_ns, event.now_ns);
                g.scroll_chain = Some(chain);
                self.gestures.insert(g_press, g);
                return (upd, CaptureTransition::Unchanged);
            }
            let mut upd = Update::consumed();
            if event.pos != chain.last_pos {
                upd.merge(self.step_scroll_chain(&mut chain, ctx, event.pos, event.device_ns, event.now_ns));
            }
            upd.merge(self.release_scroll_chain(chain, ctx, event.device_ns, event.now_ns));
            let tr = self.dispatcher.release_capture(g_press, false);
            self.settle_press(g_press, &mut g);
            return (upd, tr);
        }
        let live = g.winner.as_ref().is_none_or(|((hit, _), _)| self.owner_is_mounted(&hit.target));
        let mut out = Update::consumed();
        let mut transition = CaptureTransition::Unchanged;
        if !live || phase == Phase::Cancel || g.suppressed && g.winner.is_some() {
            self.interaction.clicks[lane.index()].clear();
            out.merge(g.cancel(ctx, &mut self.entries, &self.index, event.now_ns));
            if self.dispatcher.has_press_capture(g_press) {
                let leave = live && !g.suppressed && event.is_window_leave();
                let (cancel, change) = self.cancel_press_with(g_press, ctx, event.device_ns, event.now_ns, leave);
                out.merge(cancel);
                transition = change;
            }
            g.suppressed = true;
            g.winner = None;
        }
        let single_contact = g.paths.len() == 1 && g.recognizer.peak() == 1;
        let (mut directional_accepted, mut leaf_live_rect) = (None, None);
        let from_left = |left| if left { ControlMotion::Left } else { ControlMotion::Eligible };
        let control_motion = if single_contact && phase != Phase::Cancel {
            leaf_live_rect = update_leaf_bounds(&mut g, Some((hits, scrolls)), event.pos);
            if g.winner.is_none() && g.paths[0].first().is_some_and(|((hit, _), _)| !self.target_is_live(&hit.target)) { g.suppressed = true; }
            if g.winner.is_some() || g.suppressed {
                if (g.left || g.tap_retired) && g.winner.is_none() { self.settle_press(g_press, &mut g); }
                from_left(g.left || g.tap_retired)
            } else {
                let origin = g.recognizer.contact_origin(id).unwrap_or(event.pos);
                let delta = [event.pos[0] - origin[0], event.pos[1] - origin[1]];
                let (slop, motion, pref) = (g.policy.slop, Axis::motion(origin, event.pos, g.policy.slop), Axis::of_delta(delta));
                let other = if pref == Axis::Horizontal { Axis::Vertical } else { Axis::Horizontal };
                let scroll_axis = [pref, other].into_iter().find(|&a| {
                    a.along(delta).abs() >= slop
                        && (g.paths[0].iter().any(|(_, o)| o.admits_scroll(Intent::Drag(a)))
                            || g.scroll_parent.as_ref().is_some_and(|p| p.decl.axis == a))
                });
                let directional_crossed = (g.directional_axes[0] && delta[0].abs() >= slop)
                    || (g.directional_axes[1] && delta[1].abs() >= slop);
                let local_drag_axis = (!g.exit_drag_ready).then(|| {
                    [pref, other].into_iter().find(|&a| {
                        a.along(delta).abs() >= slop
                            && g.paths[0].iter().any(|(_, o)| !o.is_exit_or_hold() && o.admits_local(Intent::Drag(a), 1))
                    })
                }).flatten();
                if directional_crossed || (!g.exit_drag_ready && scroll_axis.is_some()) || local_drag_axis.is_some() {
                    g.tap_retired = true;
                }
                if g.left || g.tap_retired {
                    self.settle_press(g_press, &mut g);
                    self.interaction.clicks[lane.index()].clear();
                }
                let leaf_exit = g.paths[0].first().is_some_and(|(_, o)| o.is_exit_or_hold());
                if phase == Phase::Move {
                    let mut pending_dir = false;
                    if let Some(axis) = motion && let Some(claim) = g.directional.as_mut() {
                        event = event.with_presses(self.dispatcher.presses());
                        match (claim.track)(ctx, &event, axis) {
                            ClaimProgress::Accepted(binding) => directional_accepted = Some((binding, axis)),
                            ClaimProgress::Pending => pending_dir = true,
                            ClaimProgress::Cancelled => { g.suppressed = true; g.directional = None; }
                            ClaimProgress::Declined => { g.directional = None; }
                        }
                    }
                    if let Some((_, axis)) = &directional_accepted { ControlMotion::Drag(*axis) }
                    else if g.suppressed { ControlMotion::Left }
                    else if pending_dir { from_left(g.left || g.tap_retired) }
                    else if g.exit_drag_ready { motion.or_else(|| g.left.then_some(pref)).map_or(ControlMotion::Eligible, ControlMotion::Drag) }
                    else if g.left && leaf_exit { ControlMotion::Drag(pref) }
                    else if let Some(axis) = motion.filter(|&a| g.paths[0].iter().any(|(_, o)| !o.is_exit_or_hold() && o.admits_local(Intent::Drag(a), 1))) { ControlMotion::Drag(axis) }
                    else if let Some(axis) = scroll_axis { ControlMotion::Drag(axis) }
                    else { from_left(g.left || g.tap_retired) }
                } else {
                    from_left(g.left || g.tap_retired)
                }
            }
        } else { ControlMotion::Left };
        if phase != Phase::Cancel && single_contact && !g.suppressed && g.winner.is_none()
            && control_motion == ControlMotion::Eligible
            && g.deadline().is_some_and(|due| due <= event.device_ns)
        {
            let (hold_upd, hold_tr) = self.trigger_hold(g_press, &mut g, ctx, Some((hits, scrolls)),
                HoldAt { now_ns: event.now_ns, device_ns: event.device_ns, pos: Some(event.pos) });
            out.merge(hold_upd);
            transition.merge(hold_tr);
        }
        let decision = if single_contact {
            let ctrl = if g.suppressed { ControlMotion::Suppressed } else { control_motion };
            g.recognizer.contact_control(id, phase, Some(event.pos), event.device_ns, g.policy, ctrl)
        } else {
            g.recognizer.contact(id, phase, Some(event.pos), event.device_ns, g.policy, !g.suppressed)
        };
        let ended = !g.recognizer.active();
        if let Some(tap @ Intent::Tap(_)) = decision && matches!(g.winner, Some((_, Intent::Transform))) && g.taker(tap).is_some() {
            out.merge(g.cancel(ctx, &mut self.entries, &self.index, event.now_ns));
            g.winner = None;
        }
        let first = g.winner.is_none();
        if !g.suppressed {
            let mut chain_start = None;
            if first {
                if let Some((binding, axis)) = directional_accepted {
                    if self.target_is_live(&binding.0.target) {
                        g.winner = Some((binding, Intent::Drag(axis)));
                    } else {
                        g.suppressed = true;
                    }
                } else if let Some(intent) = decision.or_else(|| g.recognizer.decided()) {
                    match g.select(intent) {
                        Selection::ParentChain => chain_start = g.scroll_parent.take().map(|p| (Some(p), None)),
                        Selection::ViewportChain => if let Some(((h, _), Intent::Drag(axis))) = &g.winner
                            && C::scroll_area(ctx, &h.target).is_some()
                        {
                            chain_start = Some((None, Some((h.clone(), *axis))));
                        }
                        Selection::Standard | Selection::None => {}
                    }
                }
            } else if g.scroll_chain.is_none()
                && g.down.is_some()
                && phase == Phase::Move
                && let Some(((h, _), Intent::Drag(axis))) = &g.winner
                && C::scroll_area(ctx, &h.target).is_some()
            {
                chain_start = match g.scroll_parent.take() {
                    Some(pending) => Some((Some(pending), None)),
                    None => Some((None, Some((h.clone(), *axis)))),
                };
            }
            if let Some((pending, winner)) = chain_start {
                self.interaction.clicks[lane.index()].clear();
                if let Some(down) = g.down.take()
                    && let Some((mut chain, begin_upd, begin_tr)) = self.begin_scroll_chain(g_press, pending, winner, g.caught_offset.take(), &down, event.now_ns, ctx)
                {
                    out.merge(begin_upd);
                    transition.merge(begin_tr);
                    self.dispatcher.update_capture(g_press, &event);
                    out.merge(self.step_scroll_chain(&mut chain, ctx, event.pos, event.device_ns, event.now_ns));
                    if ended {
                        out.merge(self.release_scroll_chain(chain, ctx, event.device_ns, event.now_ns));
                        transition.merge(self.dispatcher.release_capture(g_press, false));
                    } else {
                        g.scroll_chain = Some(chain);
                    }
                } else {
                    g.suppressed = true;
                    g.winner = None;
                }
            } else if let Some(((hit, rect), intent)) = &g.winner {
                if g.paths.len() > 1 || *intent != Intent::Tap(1) {
                    self.interaction.clicks[lane.index()].clear();
                }
                if g.paths.len() > 1 {
                    if phase == Phase::Move || ended {
                        let ev = g.event(*intent, event.phase, first, event.now_ns, event.device_ns);
                        out.merge(self.route_input(&hit.owner, ctx, Some(hit), *rect, ComponentInput::ContactGesture(&ev)));
                    }
                } else if *intent == Intent::Tap(1) && !g.down_dismiss.is_empty() {
                    let surfaces = std::mem::take(&mut g.down_dismiss);
                    g.down = None;
                    self.interaction.clicks[lane.index()].clear();
                    out.consumed = true;
                    out.surfaces_dismissed = surfaces;
                } else if *intent != Intent::Hold || g.hold_drag && (g.down.is_none() || phase == Phase::Move && g.recognizer.moved()) {
                    if matches!(intent, Intent::Drag(_)) && g.down.is_some() && phase != Phase::Move {
                        if let Some(&idx) = self.index.get(&hit.owner)
                            && let Some(view) = self.entries[idx].scroll_view(ctx, &hit.target)
                        {
                            out.merge(view.settle_stopped_overshoot(g.caught_offset.take(), event.now_ns));
                        }
                    } else {
                        event.gesture = Some(*intent);
                        if let Some(mut down) = g.down.take() {
                            down.gesture = Some(*intent);
                            if *intent == Intent::Hold { (down.now_ns, down.device_ns) = (event.now_ns, event.device_ns); }
                            let down = down
                                .with_presses(self.dispatcher.presses())
                                .with_live_adjustment(g.live_adjustment)
                                .with_concurrent_overlap(g.overlapped);
                            let delivery_rect = if *intent == Intent::Tap(1) { leaf_live_rect.unwrap_or(*rect) } else { *rect };
                            let (begin, change) = self.route_pointer_tracked(ctx, Some((hits, scrolls)), down, Some((hit.clone(), delivery_rect)), Vec::new());
                            out.merge(if g.held { begin.with_menu_dismissal() } else { begin });
                            transition.merge(change);
                        }
                        let event = event
                            .with_presses(self.dispatcher.presses())
                            .with_live_adjustment(g.live_adjustment)
                            .with_concurrent_overlap(g.overlapped);
                        let (update, change) = self.route_pointer_tracked(ctx, Some((hits, scrolls)), event, current, Vec::new());
                        out.merge(update);
                        transition.merge(change);
                    }
                }
            }
        }
        if g.suppressed {
            self.interaction.clicks[lane.index()].clear();
        }
        if ended || g.winner.is_some() || g.suppressed { self.settle_press(g_press, &mut g); }
        if !ended { self.gestures.insert(g_press, g); }
        (out, transition)
    }
}
