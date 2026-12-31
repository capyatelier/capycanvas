use std::cell::RefCell;
use std::hash::Hash;

use contact_gestures::{Axis, Intent};

use crate::anim::SpringParams;
use crate::dispatch::{PointerEvent, PointerPhase, PointerSource};
use crate::paint::PaintCtx;
use crate::pointer::allows_drag_scroll;
use crate::update::Update;

const REST_EPSILON: f32 = 0.1;

fn snapped(offset: f32) -> f32 { if offset.abs() <= REST_EPSILON { 0.0 } else { offset } }

#[derive(Clone, Copy, Debug, PartialEq)]
struct HeldSwipe<P> { contact: PointerSource, press_x: f32, origin: f32, policy: P }

#[derive(Clone, Debug, PartialEq)]
pub struct SwipeReveal<K, P = ()> {
    open: Option<(K, f32)>,
    held: Option<HeldSwipe<P>>,
    tracking: bool,
    painted: RefCell<Vec<(K, f32)>>,
}

impl<K, P> Default for SwipeReveal<K, P> {
    fn default() -> Self { Self { open: None, held: None, tracking: false, painted: RefCell::default() } }
}

pub fn claims_swipe(event: &PointerEvent) -> bool {
    allows_drag_scroll(event.source) && event.gesture == Some(Intent::Drag(Axis::Horizontal))
}

impl<K: Clone + PartialEq + Hash, P: Copy> SwipeReveal<K, P> {
    pub fn is_held(&self) -> bool { self.held.is_some() }
    pub fn contact(&self) -> Option<PointerSource> { self.held.as_ref().map(|h| h.contact) }
    pub fn is_owned_by(&self, source: PointerSource) -> bool { self.contact() == Some(source) }

    pub fn press(&mut self, key: K, event: &PointerEvent, policy: P, offset: fn(P, f32, f32) -> f32) {
        let origin = offset(policy, 0.0, -self.grab(key)).max(0.0);
        self.held = Some(HeldSwipe { contact: event.source, press_x: event.pos[0], origin, policy });
    }

    pub fn step<I>(
        &mut self, event: &PointerEvent, offset: fn(P, f32, f32) -> f32, release: fn(P, f32, f32, bool) -> (f32, bool), pulled: impl FnOnce(K) -> Option<I>,
    ) -> Update<I> {
        let (Some(HeldSwipe { contact, press_x, origin, policy }), Some((key, shown))) = (self.held, self.open.clone()) else { return Update::ignored() };
        if contact != event.source { return Update::ignored(); }
        let at = offset(policy, origin, event.pos[0] - press_x);
        let (rest, pull) = match event.phase {
            PointerPhase::Down => return Update::consumed(),
            PointerPhase::Move => {
                self.track(key, at);
                return Update::consumed().with_rebuild();
            }
            PointerPhase::Up => release(policy, origin, at, true),
            PointerPhase::Cancel | PointerPhase::Leave => release(policy, origin, shown, false),
        };
        self.settle(key.clone(), rest);
        let mut update = Update::consumed().with_release().with_a11y_changed();
        if let Some(intent) = pull.then_some(key).and_then(pulled) { update.push_intent(intent); }
        update
    }

    pub fn offset(&self, key: &K) -> f32 {
        self.open.as_ref().filter(|(open, _)| open == key).map_or(0.0, |(_, offset)| *offset)
    }

    pub fn is_open(&self, key: &K) -> bool { self.offset(key) > 0.0 }

    pub fn open_key(&self) -> Option<&K> { self.open.as_ref().map(|(key, _)| key) }

    pub fn painted_offset(&self, key: &K) -> f32 {
        self.painted.borrow().iter().find(|(painted, _)| painted == key).map_or(0.0, |(_, offset)| *offset)
    }

    pub fn grab(&mut self, key: K) -> f32 {
        let painted = self.painted_offset(&key);
        self.track(key, painted);
        painted
    }

    pub fn track(&mut self, key: K, offset: f32) {
        self.open = Some((key, snapped(offset)));
        self.tracking = true;
    }

    pub fn settle(&mut self, key: K, offset: f32) {
        (self.held, self.tracking) = (None, false);
        self.open = (snapped(offset) != 0.0).then_some((key, offset));
    }

    pub fn close(&mut self) -> bool { !self.is_held() && self.cancel() }

    pub fn cancel(&mut self) -> bool {
        (self.held, self.tracking) = (None, false);
        self.open.take().is_some()
    }

    pub fn close_unless(&mut self, keep: impl FnOnce(&K, f32) -> bool) -> bool {
        let stale = self.open.as_ref().is_some_and(|(key, offset)| !keep(key, *offset));
        stale && self.cancel()
    }

    pub fn presented<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, key: &K, spring: SpringParams) -> f32 {
        let tracking = self.tracking && self.open_key() == Some(key);
        let mut painted = self.painted.borrow_mut();
        let offset = ctx.settle_value(("swipe-reveal", key), self.offset(key), tracking, spring);
        painted.retain(|(painted, _)| painted != key);
        if offset != 0.0 { painted.push((key.clone(), offset)); }
        offset
    }
}

pub fn swipe_progress(offset: f32, reveal_width: f32, pull_width: f32) -> f32 {
    let span = if offset > 0.0 { reveal_width } else { pull_width };
    if span <= 0.0 { 0.0 } else { (offset.abs() / span).min(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVEAL: f32 = 80.0;

    fn offset(limit: f32, origin: f32, travel: f32) -> f32 { (origin - travel).clamp(-limit, limit) }
    fn release(limit: f32, _: f32, at: f32, lifted: bool) -> (f32, bool) { (if lifted && at > limit * 0.5 { limit } else { 0.0 }, lifted && at < limit * -0.5) }
    fn touch(id: u64, phase: PointerPhase, x: f32) -> PointerEvent { PointerEvent::touch(id, phase, [x, 20.0], [400.0, 600.0], 0) }

    #[test]
    fn a_held_swipe_follows_its_own_contact_and_rests_open_or_closed() {
        for (end, travel, rest, pulled) in [
            (PointerPhase::Up, 60.0, REVEAL, None), (PointerPhase::Up, 20.0, 0.0, None), (PointerPhase::Cancel, 60.0, 0.0, None),
            (PointerPhase::Up, -60.0, 0.0, Some(7)), (PointerPhase::Up, -20.0, 0.0, None), (PointerPhase::Cancel, -60.0, 0.0, None),
        ] {
            let mut swipe = SwipeReveal::default();
            assert!(!swipe.step(&touch(1, PointerPhase::Move, 200.0), offset, release, Some).consumed);
            swipe.press(7u32, &touch(1, PointerPhase::Down, 200.0), REVEAL, offset);
            assert!(swipe.is_held());
            let _ = swipe.step(&touch(2, PointerPhase::Move, 100.0), offset, release, Some);
            assert_eq!(swipe.offset(&7), 0.0);
            let moved = swipe.step(&touch(1, PointerPhase::Move, 200.0 - travel), offset, release, Some);
            assert!(moved.consumed && !moved.releases_capture());
            assert_eq!(swipe.offset(&7), travel);
            let ended = swipe.step(&touch(1, end, 200.0 - travel), offset, release, Some);
            assert!(ended.releases_capture() && !swipe.is_held());
            assert_eq!(swipe.offset(&7), rest, "{end:?} {travel}");
            assert_eq!(ended.into_intents().next(), pulled, "{end:?} {travel}");
        }
    }

    #[test]
    fn only_a_sideways_finger_drag_claims_a_swipe() {
        let with = |mut event: PointerEvent, gesture| { event.gesture = gesture; claims_swipe(&event) };
        let mouse = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Down, [0.0; 2], [400.0, 600.0], 0);
        assert!(with(touch(1, PointerPhase::Down, 0.0), Some(Intent::Drag(Axis::Horizontal))));
        assert!(!with(touch(1, PointerPhase::Down, 0.0), Some(Intent::Drag(Axis::Vertical))));
        assert!(!with(touch(1, PointerPhase::Down, 0.0), None));
        assert!(!with(mouse, Some(Intent::Drag(Axis::Horizontal))));
    }
}
