use super::*;
use contact_gestures::{Axis, Contacts, Intent, Joinable, PairMotion, Phase, Policy};

pub(super) struct CaptionHandle {
    origin: [f32; 2],
    grant: Option<crate::PressGrant>,
    claims: GestureOffers,
}

pub enum ClaimProgress<T> { Pending, Declined, Accepted(T), Cancelled }
type DirectionTracker<C> = dyn for<'a> FnMut(&mut <C as Component>::EventCtx<'a>, &PointerEvent, Axis) -> ClaimProgress<ComponentHit<C>> + Send;
pub struct DirectionalClaim<C: Component> {
    pub track: Box<DirectionTracker<C>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragClaim {
    Horizontal,
    Vertical,
    Both,
    YieldingScroll,
    Direct,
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
    pub const NONE: Self = Self(0);
    pub const TAP: Self = Self(1);
    pub const HOLD: Self = Self(2);
    pub const HOLD_DRAG: Self = Self(Self::HOLD.0 | Self::DRAG_AFTER_HOLD);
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
            DragClaim::YieldingScroll => Self(Self::DRAG_BITS | Self::PREFER_SCROLL),
            DragClaim::Direct => Self(Self::TAP.0 | Self::DRAG_BITS | Self::PRESS),
        }
    }
    pub const fn scroll(axis: Axis) -> Self {
        Self(match axis { Axis::Horizontal => Self::SCROLL_H, Axis::Vertical => Self::SCROLL_V })
    }
    pub const fn direct_surface() -> Self {
        Self::drag(DragClaim::Direct)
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
    pub const fn list_row(source: PointerSource, grip: bool, swipe: bool) -> Option<Self> {
        if !crate::allows_drag_scroll(source) { return None; }
        let extra = if grip { Self::DRAG_BITS } else if swipe { Self::HORIZONTAL_BIT } else { 0 };
        Some(Self(Self::TAP.0 | Self::HOLD.0 | extra))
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
    fn offered<C: Component>(ctx: &C::EventCtx<'_>, target: &C::Target, event: &PointerEvent, rect: Rect) -> Option<Self> {
        let hold = crate::allows_long_press(event.source) && C::holds_for_context(ctx, target);
        let tooltip_hold = event.source.is_touch() && !hold && C::holds_for_tooltip(ctx, target);
        let scroll = C::scroll_area(ctx, target).filter(|b| b.max_scroll_y > 0.0 && crate::allows_drag_scroll(event.source)).map(|b| Self::scroll(b.axis));
        let offers = match (C::gesture_offers(ctx, target, event, rect), scroll) { (Some(declared), Some(scroll)) => Some(declared | scroll), (declared, scroll) => declared.or(scroll) };
        let offers = if tooltip_hold {
            let base = offers.unwrap_or(Self::TAP);
            Some(Self((base.0 & !Self::NEEDS_COMPETITOR) | Self::HOLD.0))
        } else {
            offers
        };
        offers.map(|offers| if hold { Self((offers.0 & !Self::NEEDS_COMPETITOR) | Self::HOLD_DRAG.0) } else { offers })
    }
    fn competes_with_tap(self) -> bool { self.0 & (Self::DRAG_BITS | Self::SCROLL_MASK | Self::MULTI_TAP.0) != 0 }
    fn direct(self) -> bool { self.0 & Self::PRESS != 0 }
    fn chords(self) -> bool { self.0 & Self::CHORDS != 0 }
    fn only_chords(self) -> Self { Self(self.0 & Self::CHORDS) }
    fn yields_to_scroll(self, intent: Intent) -> bool {
        matches!(intent, Intent::Drag(_)) && self.0 & Self::PREFER_SCROLL != 0
    }
    fn admits_local(self, intent: Intent, fingers: usize) -> bool {
        self.0 & match intent {
            Intent::Tap(1) => Self::TAP.0,
            Intent::Tap(_) => Self::MULTI_TAP.0,
            Intent::Hold if fingers == 1 => Self::HOLD.0,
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

type OfferedTarget<T, K> = ((RoutedHit<T, K>, Rect), GestureOffers);
type OfferPath<C> = Vec<OfferedTarget<<C as Component>::Target, <C as Component>::Key>>;
pub(super) struct MountedContacts<C: Component> {
    recognizer: Contacts,
    policy: Policy,
    pub(super) source: PointerSource,
    down: Option<PointerEvent>,
    paths: Vec<OfferPath<C>>,
    winner: Option<(ComponentHit<C>, Intent)>,
    press: Option<(C::Key, C::Target)>,
    directional: Option<DirectionalClaim<C>>,
    hold_drag: bool,
    held: bool,
    suppressed: bool,
    on_leaf: bool,
    pub(super) direct: bool,
    mouse_hold: bool,
}

impl<C: Component> MountedContacts<C> {
    fn new(source: PointerSource, policy: Policy) -> Self {
        Self { recognizer: Contacts::default(), policy, source, down: None, paths: Vec::new(),
            winner: None, press: None, directional: None, hold_drag: false, held: false, suppressed: false, on_leaf: true, direct: false, mouse_hold: false }
    }
    pub(super) fn pending_tap_contact(&self) -> Option<(C::Key, C::Target)> where C::Target: Clone {
        if self.direct || self.suppressed || self.winner.is_some() || !self.on_leaf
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
        Self::observe(event, vec![(hit, if context { GestureOffers::HOLD_DRAG } else { GestureOffers::HOLD })], policy)
    }
    fn observe(event: PointerEvent, path: OfferPath<C>, policy: Policy) -> Self {
        let mut group = Self::new(event.source, policy);
        group.direct = true;
        group.recognizer.contact(contact_id(event.source), Phase::Down, Some(event.pos), event.device_ns, policy, true);
        group.add(event, path);
        group
    }
    fn chord_takes_over(&self, joining: &OfferPath<C>, event: &PointerEvent) -> bool where C::Target: PartialEq {
        let Some(first) = self.paths.first().filter(|_| self.recognizer.contact_position(contact_id(event.source)).is_none()) else { return false };
        match self.recognizer.joinable_at(event.device_ns, self.policy) {
            Joinable::Nothing => false,
            Joinable::AnyChord => first.iter().any(|(_, offers)| offers.chords()),
            Joinable::Transform => first.iter().any(|((hit, _), offers)| offers.admits(Intent::Transform, 2)
                && joining.iter().any(|((other, _), joined)| other == hit && joined.admits(Intent::Transform, 2))),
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
    fn holds(&self) -> bool { crate::allows_long_press(self.source) || self.direct || self.mouse_hold }
    pub(super) fn deadline(&self) -> Option<u64> {
        (!self.suppressed && self.winner.is_none() && (self.holds() || self.paths.first()?.iter().any(|(_, o)| o.0 & GestureOffers::DRAG_AFTER_HOLD != 0)) &&
            self.paths.first()?.iter().any(|(_, offers)| offers.admits(Intent::Hold, self.paths.len())))
            .then(|| self.recognizer.repeat_deadline()).flatten()
    }
    fn event(&self, intent: Intent, phase: PointerPhase, first: bool, now_ns: u64, device_ns: u64) -> ContactGesture<'_, C::Target, C::Key> {
        ContactGesture { intent, phase, first, now_ns, device_ns, policy: self.policy, paths: &self.paths,
            pair: self.recognizer.pair_motion().or_else(|| self.recognizer.released_pair(self.policy)) }
    }
    pub(super) fn cancel(&self, ctx: &mut C::EventCtx<'_>, entries: &mut [C], index: &HashMap<C::Key, usize>) -> Update<C::Msg> {
        if self.paths.len() > 1 && let Some(((hit, rect), intent)) = &self.winner && let Some(&i) = index.get(&hit.owner) {
            return entries[i].handle(ctx, Some(hit), *rect, ComponentInput::ContactGesture(&self.event(*intent, PointerPhase::Cancel, false, 0, 0)));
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
    ) -> (OfferPath<C>, Vec<(Option<ctk_scene::ScrollId>, crate::hit::ScrollViewportMark)>)
    where C::Target: Clone {
        let mut path = Vec::new();
        let mut meta = Vec::new();
        for (_, hit, rect, sid, vp) in hits.hit_path_entries_for(event.pos, scrolls, Some(event.source)) {
            let offers = GestureOffers::offered::<C>(ctx, &hit.target, event, rect).unwrap_or(GestureOffers::NONE);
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
    fn join_reach(&self, ctx: &C::EventCtx<'_>, path: &mut OfferPath<C>, event: &PointerEvent) where C::Target: Clone + PartialEq {
        let Some(first) = self.paths.first() else { return };
        for ((hit, rect), _) in first {
            let joins = C::additional_contact_reach(ctx, &hit.target, *rect).is_some_and(|reach| reach.contains(event.pos));
            if joins && !path.iter().any(|((other, _), _)| other == hit) {
                let offers = GestureOffers::offered::<C>(ctx, &hit.target, event, *rect).unwrap_or(GestureOffers::NONE);
                path.push(((hit.clone(), *rect), offers));
            }
        }
    }
    fn select(&mut self, intent: Intent) -> bool where C::Target: Clone + PartialEq {
        let Some(first) = self.paths.first() else { return false };
        let fingers = self.paths.len();
        let has_scroll = fingers == 1 && first.iter().any(|(_, offers)| offers.admits_scroll(intent));
        let found = first.iter().find(|((hit, _), offers)| {
            let local = offers.admits_local(intent, fingers) && !(has_scroll && offers.yields_to_scroll(intent));
            let scroll = fingers == 1 && offers.admits_scroll(intent);
            (local || scroll) && self.paths[1..].iter()
                .all(|path| path.iter().any(|((other, _), offers)| other == hit && offers.admits_local(intent, fingers)))
        });
        self.hold_drag = intent == Intent::Hold && found.is_some_and(|(_, offers)| offers.0 & GestureOffers::DRAG_AFTER_HOLD != 0);
        self.winner = found.map(|(hit, _)| (hit.clone(), intent));
        self.suppressed = found.is_none();
        found.is_some()
    }
}

fn contact_id(source: PointerSource) -> u64 {
    match source { PointerSource::Touch { id } => id, _ => 0 }
}

#[cfg(debug_assertions)]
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

fn contact_phase(phase: PointerPhase) -> Phase {
    match phase {
        PointerPhase::Down => Phase::Down, PointerPhase::Move => Phase::Move,
        PointerPhase::Up => Phase::Up, PointerPhase::Cancel | PointerPhase::Leave => Phase::Cancel,
    }
}

pub(super) fn observe_direct<C: Component>(group: &mut Option<MountedContacts<C>>, event: &PointerEvent) -> bool {
    let Some(g) = group.as_mut().filter(|g| g.direct && g.source == event.source) else { return false };
    let phase = contact_phase(event.phase);
    if phase == Phase::Down { *group = None; return false; }
    let consumed = g.winner.is_some();
    g.recognizer.contact(contact_id(event.source), phase, Some(event.pos), event.device_ns, g.policy, true);
    if !g.recognizer.active() { *group = None; }
    consumed
}

impl<C: Component> Components<C> {
    fn trigger_hold(
        &mut self,
        lane: ContactLane,
        g: &mut MountedContacts<C>,
        ctx: &mut C::EventCtx<'_>,
        now_ns: u64,
        device_ns: u64,
    ) -> (Update<C::Msg>, CaptureTransition)
    where
        C::Target: Clone + PartialEq,
    {
        let mut out = (Update::ignored(), CaptureTransition::Unchanged);
        let undecided = (g.hold_drag, g.suppressed);
        g.select(Intent::Hold);
        let mut declined = false;
        if (!g.hold_drag || g.holds())
            && let Some(((hit, rect), _)) = &g.winner
            && self.target_is_live(&hit.target)
        {
            let ev = g.event(Intent::Hold, PointerPhase::Move, true, now_ns, device_ns);
            let input = if g.paths.len() == 1
                && let Some(down) = &g.down
            {
                let pos = g.recognizer.contact_position(contact_id(g.source)).unwrap_or(down.pos);
                ComponentInput::LongPress(LongPressEvent { source: g.source, pos, modifiers: down.modifiers, now_ns })
            } else {
                ComponentInput::ContactGesture(&ev)
            };
            let update = self.route_input(&hit.owner, ctx, Some(hit), *rect, input);
            declined = !update.consumed && update.ops.is_empty();
            if !declined {
                self.interaction.clicks.clear();
            }
            if g.direct && !declined {
                let (cancel, transition) = self.cancel_lane_now(lane, ctx, now_ns);
                out.0.merge(cancel);
                if out.1 == CaptureTransition::Unchanged && transition != CaptureTransition::Unchanged {
                    out.1 = transition;
                }
                g.direct = !g.hold_drag;
            }
            g.held = g.hold_drag && !declined;
            if !declined {
                out.0.merge(update);
            }
        }
        if declined {
            g.winner = None;
            (g.hold_drag, g.suppressed) = undecided;
            g.recognizer.decline_hold();
        } else {
            g.recognizer.advance(device_ns);
            self.settle_press(lane, g);
        }
        out
    }

    pub(crate) fn tick_gesture(&mut self, ctx: &mut C::EventCtx<'_>, now_ns: u64) -> (Update<C::Msg>, CaptureTransition)
    where C::Target: Clone + PartialEq {
        let mut out = (Update::ignored(), CaptureTransition::Unchanged);
        for lane in ContactLane::PRIORITY {
            let Some(mut g) = self.gestures[lane.index()].take() else { continue };
            if g.deadline().is_some_and(|due| now_ns >= due) {
                let (upd, tr) = self.trigger_hold(lane, &mut g, ctx, now_ns, now_ns);
                out.0.merge(upd);
                if out.1 == CaptureTransition::Unchanged && tr != CaptureTransition::Unchanged {
                    out.1 = tr;
                }
            }
            self.gestures[lane.index()] = Some(g);
            self.sync_contact(lane);
        }
        out
    }

    fn pressed_within_slop(&self, lane: ContactLane, hits: &OwnedHits<C::Target, C::Key>, scrolls: &[crate::ScrollHitOffset], event: &PointerEvent,
        current: Option<ComponentHit<C>>) -> Option<ComponentHit<C>> where C::Target: Clone + PartialEq {
        if !matches!(event.phase, PointerPhase::Move | PointerPhase::Up) { return current; }
        let pressed = self.interaction.pressed_in(lane).cloned().or_else(|| self.gestures[lane.index()].as_ref()
            .and_then(|g| g.paths.first()?.first()).map(|((hit, _), _)| (hit.owner.clone(), hit.target.clone())));
        let Some((owner, target)) = pressed else { return current };
        if current.as_ref().is_some_and(|(hit, _)| hit.owner == owner && hit.target == target) { return current; }
        hits.rect_of(scrolls, &target).filter(|rect| rect.expand(self.gesture_policy.slop).contains(event.pos))
            .map(|rect| (RoutedHit { owner, target }, rect)).or(current)
    }

    fn press_directly(&mut self, ctx: &mut C::EventCtx<'_>, mut path: OfferPath<C>, event: PointerEvent, current: Option<ComponentHit<C>>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let (lane, down) = (ContactLane::of(event.source), event.with_phase(PointerPhase::Down));
        let routed = self.route_pointer_with_hit_tracked(ctx, event, current);
        for (_, offers) in &mut path { *offers = offers.only_chords(); }
        self.gestures[lane.index()] = Some(MountedContacts::observe(down, path, self.gesture_policy));
        routed
    }

    fn take_over_as_chord(&mut self, lane: ContactLane, ctx: &mut C::EventCtx<'_>, path: OfferPath<C>, event: PointerEvent,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let Some(mut group) = self.gestures[lane.index()].take() else { return (Update::ignored(), CaptureTransition::Unchanged) };
        let (cancelled, transition) = self.cancel_lane_now(lane, ctx, event.now_ns);
        group.direct = false;
        group.recognizer.contact(contact_id(event.source), Phase::Down, Some(event.pos), event.device_ns, group.policy, true);
        group.add(event, path);
        self.gestures[lane.index()] = Some(group);
        let mut out = Update::consumed();
        out.merge(cancelled);
        (out, transition)
    }

    fn settle_press(&mut self, lane: ContactLane, g: &mut MountedContacts<C>) where C::Target: PartialEq {
        if let Some(press) = g.press.take() && self.interaction.pressed_in(lane) == Some(&press) {
            self.interaction.take_pressed_in(lane);
        }
    }

    fn caption_handoff(&mut self, ctx: &mut C::EventCtx<'_>, hits: &OwnedHits<C::Target, C::Key>, lane: ContactLane,
        event: &PointerEvent, current: Option<&ComponentHit<C>>,
    ) -> Option<(Update<C::Msg>, CaptureTransition)> where C::Target: Clone + PartialEq {
        let slot = lane.index();
        match event.phase {
            PointerPhase::Down => {
                self.captions[slot] = current.filter(|_| !event.source.is_touch() && !self.dispatcher.has_lane_capture(lane) && hits.caption_beneath(event.pos))
                    .map(|(leaf, rect)| {
                        let declared = GestureOffers::offered::<C>(ctx, &leaf.target, event, *rect).unwrap_or(GestureOffers::NONE);
                        let directional = if C::directional_claim(ctx, leaf, *rect, event).is_some() { GestureOffers::drag(DragClaim::Both) } else { GestureOffers::NONE };
                        CaptionHandle { origin: event.pos, grant: event.take_press_grant(), claims: declared | directional | C::drag_claims(ctx, &leaf.target) }
                    });
                None
            }
            PointerPhase::Move => {
                if !self.captions[slot].as_ref().is_some_and(|handle| event.moved_past(handle.origin)) { return None; }
                let handle = self.captions[slot].take()?;
                let delta = [event.pos[0] - handle.origin[0], event.pos[1] - handle.origin[1]];
                let axis = if delta[0].abs() >= delta[1].abs() { Axis::Horizontal } else { Axis::Vertical };
                if handle.claims.admits(Intent::Drag(axis), 1) { return None; }
                let grant = handle.grant?;
                let mut out = Update::consumed();
                if let Some(mut group) = self.gestures[slot].take() {
                    out.merge(group.cancel(ctx, &mut self.entries, &self.index));
                    self.settle_press(lane, &mut group);
                }
                let (cancel, change) = if self.dispatcher.has_lane_capture(lane) {
                    self.cancel_lane_now(lane, ctx, event.now_ns)
                } else {
                    (Update::ignored(), CaptureTransition::Unchanged)
                };
                out.merge(cancel);
                Some((out.with_menu_dismissal().with_window_command(crate::WindowCommand::StartMove(grant)), change))
            }
            _ => {
                self.captions[slot] = None;
                None
            }
        }
    }

    pub(crate) fn route_mounted_pointer(&mut self, ctx: &mut C::EventCtx<'_>, hits: &OwnedHits<C::Target,C::Key>,
        scrolls: &[crate::ScrollHitOffset], event: PointerEvent, current: Option<ComponentHit<C>>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let lane = ContactLane::of(event.source);
        let result = self.route_mounted_pointer_inner(ctx, hits, scrolls, event, current);
        self.sync_contact(lane);
        result
    }

    fn route_mounted_pointer_inner(&mut self, ctx: &mut C::EventCtx<'_>, hits: &OwnedHits<C::Target,C::Key>,
        scrolls: &[crate::ScrollHitOffset], event: PointerEvent, current: Option<ComponentHit<C>>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let lane = ContactLane::of(event.source);
        let mut event = event.with_slop(self.gesture_policy.slop).with_double_click(self.double_click);
        let current = self.pressed_within_slop(lane, hits, scrolls, &event, current);
        if let Some(handoff) = self.caption_handoff(ctx, hits, lane, &event, current.as_ref()) { return handoff; }
        let phase = contact_phase(event.phase);
        if let Some(g) = self.gestures[lane.index()].as_ref().filter(|g| g.direct) {
            let joining = (phase == Phase::Down && event.source.is_touch()).then(|| {
                let mut path = MountedContacts::<C>::path_at(ctx, hits, scrolls, &event);
                g.join_reach(ctx, &mut path, &event);
                path
            }).filter(|path| g.chord_takes_over(path, &event));
            return match joining {
                Some(path) => self.take_over_as_chord(lane, ctx, path, event),
                None => self.route_pointer_with_hit_tracked(ctx, event, current),
            };
        }
        let id = contact_id(event.source);
        let mut down_path = None;
        if self.gestures[lane.index()].is_none() {
            let Some((leaf, rect)) = current.as_ref().filter(|_| phase == Phase::Down && !self.dispatcher.has_lane_capture(lane)) else {
                return self.route_pointer_with_hit_tracked(ctx, event, current);
            };
            let directional = C::directional_claim(ctx, leaf, *rect, &event);
            let ordinary = GestureOffers::offered::<C>(ctx, &leaf.target, &event, *rect);
            let drag_scroll_source = crate::allows_drag_scroll(event.source);
            let (mut path, meta) = if directional.is_some() || ordinary.is_some() || drag_scroll_source {
                MountedContacts::<C>::path_with_scroll_meta(ctx, hits, scrolls, &event)
            } else {
                (Vec::new(), Vec::new())
            };
            let has_scroll = drag_scroll_source && path.iter().any(|(_, offers)| offers.is_scroll_viewport());
            if directional.is_none() && ordinary.is_some_and(GestureOffers::direct) { return self.press_directly(ctx, path, event, current); }
            #[cfg(debug_assertions)]
            if drag_scroll_source {
                assert_scroll_path_valid::<C>(ctx, hits, &path, &meta, has_scroll);
            }
            if directional.is_none() && ordinary.is_none() && !has_scroll {
                return self.route_pointer_with_hit_tracked(ctx, event, current);
            }
            if ordinary.is_none() && let Some(first) = path.first_mut() {
                first.1 = if has_scroll { GestureOffers::TAP } else { GestureOffers::TAP | GestureOffers::drag(DragClaim::Both) };
            }
            let has_competitor = directional.is_some()
                || path.first().is_some_and(|(_, offers)| offers.0 & (GestureOffers::SCROLL_MASK | GestureOffers::MULTI_TAP.0 | GestureOffers::HOLD.0) != 0)
                || path.iter().skip(1).any(|(_, offers)| offers.competes_with_tap());
            if path.first().is_some_and(|(_, offers)| offers.0 & GestureOffers::NEEDS_COMPETITOR != 0) && !has_competitor {
                return self.route_pointer_with_hit_tracked(ctx, event, current);
            }
            let mut group = MountedContacts::new(event.source, self.gesture_policy);
            group.mouse_hold = C::holds_from_mouse(ctx, &leaf.target);
            group.directional = directional;
            let scrolls = drag_scroll_source && path.iter().any(|(_, offers)| offers.0 & (GestureOffers::SCROLL_MASK | GestureOffers::PREFER_SCROLL) != 0);
            if path.first().is_some_and(|(_, offers)| (offers.0 & GestureOffers::NEEDS_COMPETITOR != 0 && offers.0 & GestureOffers::DRAG_BITS == 0) || (offers.0 & GestureOffers::TAP.0 != 0 && !scrolls)) {
                group.press = Some((leaf.owner.clone(), leaf.target.clone()));
                self.interaction.set_pressed_in(lane, group.press.clone());
            }
            down_path = Some(path);
            self.gestures[lane.index()] = Some(group);
        }
        let mut g = self.gestures[lane.index()].take().unwrap();
        if !(event.source == g.source || (event.source.is_touch() && g.source.is_touch())) {
            self.gestures[lane.index()] = Some(g);
            return (Update::ignored(), CaptureTransition::Unchanged);
        }
        if phase == Phase::Down {
            if g.winner.is_some() || g.down.is_some() && !event.source.is_touch() {
                self.gestures[lane.index()] = Some(g);
                return (Update::consumed(), CaptureTransition::Unchanged);
            }
            let mut path = down_path.unwrap_or_else(|| MountedContacts::<C>::path_at(ctx, hits, scrolls, &event));
            if event.source.is_touch() { g.join_reach(ctx, &mut path, &event); }
            if g.directional.is_some() && matches!(g.recognizer.decided(), Some(Intent::Drag(_))) {
                g.suppressed = true;
            }
            let eligible = !g.suppressed;
            g.recognizer.contact(id, phase, Some(event.pos), event.device_ns, g.policy, eligible);
            g.add(event, path);
            self.gestures[lane.index()] = Some(g);
            return (Update::consumed(), CaptureTransition::Unchanged);
        }
        if g.recognizer.contact_position(id).is_none() {
            self.gestures[lane.index()] = Some(g);
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        if phase == Phase::Move && g.paths.len() == 1 {
            g.on_leaf = g.paths[0].first().is_some_and(|((leaf, _), _)| {
                current.as_ref().is_some_and(|(under, _)| under == leaf)
            });
        }
        let live = g.winner.as_ref().is_none_or(|((hit, _), _)| self.target_is_live(&hit.target));
        let mut out = Update::consumed();
        let mut transition = CaptureTransition::Unchanged;
        if !live || phase == Phase::Cancel || g.suppressed && g.winner.is_some() {
            self.interaction.clicks.clear();
            out.merge(g.cancel(ctx, &mut self.entries, &self.index));
            if self.dispatcher.has_lane_capture(lane) {
                let leave = live && !g.suppressed && event.is_window_leave();
                let (cancel, change) = self.cancel_lane_with(lane, ctx, event.device_ns, event.now_ns, leave);
                out.merge(cancel);
                transition = change;
            }
            g.suppressed = true;
            g.winner = None;
        }
        if phase != Phase::Cancel
            && g.paths.len() == 1
            && g.deadline().is_some_and(|deadline| deadline <= event.device_ns)
        {
            let (hold_upd, hold_tr) = self.trigger_hold(lane, &mut g, ctx, event.now_ns, event.device_ns);
            out.merge(hold_upd);
            if transition == CaptureTransition::Unchanged && hold_tr != CaptureTransition::Unchanged {
                transition = hold_tr;
            }
        }
        let decision = g.recognizer.contact(id,phase,Some(event.pos),event.device_ns,g.policy,!g.suppressed);
        let ended = !g.recognizer.active();
        let first = g.winner.is_none();
        if !g.suppressed {
            if first && let Some(intent) = decision.or_else(|| g.recognizer.decided()) {
                let released_without_owner = phase == Phase::Up && (intent == Intent::Tap(1) && g.paths[0].first().is_none_or(|((hit,_),_)|
                    current.as_ref().is_none_or(|(under,_)| under != hit)) || matches!(intent, Intent::Drag(_)) && g.directional.is_some());
                let progress = if released_without_owner {
                    Some(ClaimProgress::Cancelled)
                } else if phase == Phase::Move && g.paths.len() == 1 && let Intent::Drag(axis) = intent {
                    g.directional.as_mut().map(|claim| (claim.track)(ctx, &event, axis))
                } else { None };
                match progress {
                    Some(ClaimProgress::Pending) => {}
                    Some(ClaimProgress::Cancelled) => g.suppressed = true,
                    Some(ClaimProgress::Accepted(binding)) => {
                        if self.target_is_live(&binding.0.target) { g.winner = Some((binding, intent)); }
                        else { g.suppressed = true; }
                    }
                    _ => { g.select(intent); }
                }
            }
            if let Some(((hit, rect), intent)) = &g.winner {
                if g.paths.len() > 1 || *intent != Intent::Tap(1) {
                    self.interaction.clicks.clear();
                }
                if g.paths.len() > 1 {
                    if phase == Phase::Move || ended {
                        let ev = g.event(*intent, event.phase, first, event.now_ns, event.device_ns);
                        out.merge(self.route_input(&hit.owner, ctx, Some(hit), *rect, ComponentInput::ContactGesture(&ev)));
                    }
                } else if *intent != Intent::Hold || g.hold_drag && (g.down.is_none() || phase == Phase::Move && g.recognizer.moved()) {
                    event.gesture = Some(*intent);
                    if let Some(mut down) = g.down.take() {
                        down.gesture = Some(*intent);
                        if *intent == Intent::Hold { (down.now_ns, down.device_ns) = (event.now_ns, event.device_ns); }
                        let (begin, change) = self.route_pointer_with_hit_tracked(ctx, down, Some((hit.clone(),*rect)));
                        out.merge(if g.held { begin.with_menu_dismissal() } else { begin }); transition = change;
                    }
                    let (update, change) = self.route_pointer_with_hit_tracked(ctx, event, current);
                    out.merge(update);
                    if change != CaptureTransition::Unchanged { transition = change; }
                }
            }
        }
        if g.suppressed {
            self.interaction.clicks.clear();
        }
        if ended || g.winner.is_some() || g.suppressed { self.settle_press(lane, &mut g); }
        if !ended { self.gestures[lane.index()] = Some(g); }
        (out, transition)
    }
}
