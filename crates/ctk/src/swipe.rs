use std::cell::RefCell;
use std::hash::Hash;

use crate::anim::Transition;
use crate::paint::PaintCtx;

const REST_EPSILON: f32 = 0.1;

fn snapped(offset: f32) -> f32 { if offset.abs() <= REST_EPSILON { 0.0 } else { offset } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeMotion { pub reveal: Transition, pub pull: Transition }

#[derive(Clone, Debug, PartialEq)]
pub struct SwipeReveal<K> {
    open: Option<(K, f32)>,
    tracking: bool,
    painted: RefCell<Vec<(K, f32)>>,
}

impl<K> Default for SwipeReveal<K> {
    fn default() -> Self { Self { open: None, tracking: false, painted: RefCell::default() } }
}

impl<K: Clone + PartialEq + Hash> SwipeReveal<K> {
    pub fn offset(&self, key: &K) -> f32 {
        self.open.as_ref().filter(|(open, _)| open == key).map_or(0.0, |(_, offset)| *offset)
    }

    pub fn is_open(&self, key: &K) -> bool { self.offset(key) > 0.0 }

    pub fn open_key(&self) -> Option<&K> { self.open.as_ref().map(|(key, _)| key) }

    pub fn grab(&mut self, key: K) -> f32 {
        let painted = self.painted.get_mut().iter().find(|(painted, _)| *painted == key).map_or(0.0, |(_, offset)| *offset);
        self.track(key, painted);
        painted
    }

    pub fn track(&mut self, key: K, offset: f32) {
        self.open = Some((key, snapped(offset)));
        self.tracking = true;
    }

    pub fn settle(&mut self, key: K, offset: f32) {
        self.tracking = false;
        self.open = (snapped(offset) != 0.0).then_some((key, offset));
    }

    pub fn close(&mut self) -> bool {
        self.tracking = false;
        self.open.take().is_some()
    }

    pub fn close_unless(&mut self, keep: impl FnOnce(&K, f32) -> bool) -> bool {
        let stale = self.open.as_ref().is_some_and(|(key, offset)| !keep(key, *offset));
        stale && self.close()
    }

    pub fn presented<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, key: &K, motion: SwipeMotion) -> f32 {
        let tracking = self.tracking && self.open_key() == Some(key);
        let mut painted = self.painted.borrow_mut();
        let pulled = painted.iter().any(|(painted, offset)| painted == key && *offset < 0.0);
        let settle = if pulled { motion.pull } else { motion.reveal };
        let offset = ctx.transition_value(("swipe-reveal", key), self.offset(key), (!tracking).then_some(settle));
        painted.retain(|(painted, _)| painted != key);
        if offset != 0.0 { painted.push((key.clone(), offset)); }
        offset
    }
}

pub fn swipe_progress(offset: f32, reveal_width: f32, pull_width: f32) -> f32 {
    let span = if offset > 0.0 { reveal_width } else { pull_width };
    if span <= 0.0 { 0.0 } else { (offset.abs() / span).min(1.0) }
}

