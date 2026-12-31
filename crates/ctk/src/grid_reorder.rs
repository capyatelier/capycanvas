use std::collections::HashSet;
use std::hash::Hash;

use ctk_scene::Rect;

use crate::anim::Transition;
use crate::component::ScrollView;
use crate::dispatch::{OptimisticValue, PointerEvent};
use crate::paint::PaintCtx;
use crate::reorder::{ReorderDrag, ReorderStep, SLOT_REST_NS, SpringLoad};
use crate::style::{Lerp, MotionTokens};
use crate::tree::hash_key;
use crate::update::Update;
use crate::widget::ScrollBinding;

const LANDING_NS: u64 = MotionTokens::DEFAULT.row_shift.as_nanos() as u64;

pub fn locate_visible_slot<K: Copy + Eq + Hash>(
    visible: Rect,
    pos: [f32; 2],
    count: usize,
    slot_at: impl FnOnce([f32; 2]) -> Option<usize>,
    arr: &Arrangement<K>,
) -> GridHit<K, ()> {
    if !visible.contains(pos) {
        return GridHit::Outside;
    }
    match slot_at(pos) {
        None => GridHit::Keep,
        Some(slot) if slot >= count => GridHit::Before(None),
        Some(slot) => GridHit::Before(arr.before_for_slot(slot)),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn locate_grid<K: Copy + Eq + Hash>(
    grid: &crate::Grid,
    bounds: Rect,
    viewport: Rect,
    count: usize,
    has_trailing: bool,
    pos: [f32; 2],
    scroll_y: f32,
    arr: &Arrangement<K>,
) -> GridHit<K, ()> {
    let screen = bounds.translate(0.0, -scroll_y);
    let visible = if viewport.is_empty() { screen } else { screen.intersect(viewport) };
    let total = count + usize::from(has_trailing);
    locate_visible_slot(
        visible,
        pos,
        count,
        |p| grid.slot_at(bounds.width, [p[0] - bounds.x, p[1] - (bounds.y - scroll_y)], total),
        arr,
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrangement<K> {
    rest: Vec<K>,
    moving: Vec<K>,
    gap: usize,
}

impl<K: Copy + Eq + Hash> Arrangement<K> {
    pub fn lift(keys: &[K], moving: Vec<K>, grabbed: K) -> Option<Self> {
        let grabbed_index = keys.iter().position(|&k| k == grabbed)?;
        let mut moving_set: HashSet<K> = moving.into_iter().collect();
        moving_set.insert(grabbed);
        let mut picked = Vec::with_capacity(moving_set.len());
        let mut picked_set = HashSet::with_capacity(moving_set.len());
        let mut rest = Vec::with_capacity(keys.len());
        let mut gap = 0usize;
        for (index, &key) in keys.iter().enumerate() {
            if moving_set.contains(&key) {
                if picked_set.insert(key) {
                    picked.push(key);
                }
            } else {
                if index < grabbed_index {
                    gap += 1;
                }
                rest.push(key);
            }
        }
        Some(Self { rest, moving: picked, gap })
    }

    pub fn at(&self, slot: usize) -> Option<K> {
        if slot < self.gap {
            self.rest.get(slot).copied()
        } else if slot < self.gap + self.moving.len() {
            self.moving.get(slot - self.gap).copied()
        } else {
            self.rest.get(slot - self.moving.len()).copied()
        }
    }

    pub fn slot_of(&self, key: K) -> Option<usize> {
        if let Some(pos) = self.moving.iter().position(|&k| k == key) {
            return Some(self.gap + pos);
        }
        let pos = self.rest.iter().position(|&k| k == key)?;
        Some(if pos < self.gap { pos } else { pos + self.moving.len() })
    }

    pub fn order(&self) -> Vec<K> {
        let (head, tail) = self.rest.split_at(self.gap);
        head.iter().chain(&self.moving).chain(tail).copied().collect()
    }

    pub fn slots(&self) -> usize {
        self.rest.len() + self.moving.len()
    }

    pub fn before(&self) -> Option<K> {
        self.rest.get(self.gap).copied()
    }

    pub fn moving(&self) -> &[K] {
        &self.moving
    }

    pub fn is_moving(&self, key: K) -> bool {
        self.moving.contains(&key)
    }

    pub fn before_for_slot(&self, slot: usize) -> Option<K> {
        self.rest.get(slot).copied()
    }

    pub fn slot_for_gap(&self, gap_cell: usize) -> usize {
        let block_end = self.gap + self.moving.len();
        if gap_cell <= self.gap {
            gap_cell
        } else if gap_cell >= block_end {
            (gap_cell - self.moving.len()).min(self.rest.len())
        } else {
            self.gap
        }
    }

    pub fn before_for_gap(&self, gap_cell: usize) -> Option<K> {
        self.before_for_slot(self.slot_for_gap(gap_cell))
    }

    pub fn move_before(&mut self, before: Option<K>) -> bool {
        let next_gap = match before {
            Some(target) => match self.rest.iter().position(|&k| k == target) {
                Some(pos) => pos,
                None => return false,
            },
            None => self.rest.len(),
        };
        if self.gap == next_gap {
            return false;
        }
        self.gap = next_gap;
        true
    }

    pub fn move_gap_to(&mut self, gap_cell: usize) -> bool {
        let target = self.before_for_gap(gap_cell);
        self.move_before(target)
    }

    pub fn rebase(&mut self, current: &[K], grabbed: K) -> bool {
        let live: HashSet<K> = current.iter().copied().collect();
        if !live.contains(&grabbed) {
            return false;
        }
        self.moving.retain(|k| live.contains(k));
        if self.moving.is_empty() {
            return false;
        }
        let moving_set: HashSet<K> = self.moving.iter().copied().collect();
        let next_rest: Vec<K> = current.iter().copied().filter(|k| !moving_set.contains(k)).collect();
        if next_rest == self.rest {
            return true;
        }
        let old_before = self.before();
        let old_rest = std::mem::replace(&mut self.rest, next_rest);
        let rest_set: HashSet<K> = self.rest.iter().copied().collect();
        let next_before = old_before.and_then(|target| {
            if rest_set.contains(&target) {
                Some(target)
            } else {
                old_rest
                    .iter()
                    .position(|&k| k == target)
                    .and_then(|pos| old_rest[pos + 1..].iter().find(|k| rest_set.contains(k)).copied())
            }
        });
        self.gap = next_before
            .and_then(|target| self.rest.iter().position(|&k| k == target))
            .unwrap_or(self.rest.len());
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridHit<K, T = ()> {
    Target(T),
    Opens { target: Option<T>, key: u64 },
    Before(Option<K>),
    RestBefore(Option<K>),
    Keep,
    Outside,
}

#[derive(Debug)]
pub enum GridEvent<'a, K> {
    Lift { key: K, moving: Vec<K>, grab: Rect, event: &'a PointerEvent },
    Pointer(&'a PointerEvent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridStep<K, T = ()> {
    Moved,
    Open,
    Drop { moving: Vec<K>, before: Option<K>, order: Vec<K> },
    Transfer { moving: Vec<K>, target: T },
    Cancelled,
}

#[derive(Clone, Debug)]
struct HeldGridDrag<K> {
    reorder: ReorderDrag<K>,
    arrangement: Arrangement<K>,
    grabbed: K,
    shifted: bool,
    rest_before: Option<(Option<K>, u64)>,
    origins: Option<Vec<(K, Rect)>>,
}

enum Reconciled<K> {
    Cancelled,
    Ready { base: Vec<K>, changed: bool },
}

#[derive(Clone, Debug)]
pub struct GridDrag<K> {
    held: Option<HeldGridDrag<K>>,
    pending: OptimisticValue<Vec<K>>,
    landing: Option<(K, u64)>,
}

impl<K: Copy + Eq + Hash> Default for GridDrag<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq + Hash> GridDrag<K> {
    pub const fn new() -> Self {
        Self {
            held: None,
            pending: OptimisticValue::new(),
            landing: None,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.held.is_none() && !self.pending.is_pending()
    }

    pub fn awaiting_rest(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.rest_before.is_some())
    }

    pub fn wait_for(&mut self, order: Vec<K>, seq: u64) {
        self.pending.set(order, Some(seq));
    }

    pub fn slot_at(&self, keys: &[K], slot: usize) -> Option<K> {
        if let Some(held) = &self.held {
            return held.arrangement.at(slot);
        }
        if let Some(waiting) = self.pending.get() {
            return waiting.get(slot).copied();
        }
        keys.get(slot).copied()
    }

    pub fn order(&self, keys: &[K]) -> Vec<K> {
        if let Some(held) = &self.held {
            return held.arrangement.order();
        }
        self.base_order(keys)
    }

    pub fn is_lifted(&self, key: K) -> bool {
        self.held.as_ref().is_some_and(|held| held.arrangement.is_moving(key))
    }

    pub fn moving(&self) -> &[K] {
        self.held.as_ref().map_or(&[], |held| held.arrangement.moving())
    }

    pub fn gather_from(&mut self, origins: impl IntoIterator<Item = (K, Rect)>) {
        let Some(held) = self.held.as_mut() else { return };
        if held.arrangement.moving().len() <= 1 {
            return;
        }
        held.origins = Some(
            origins
                .into_iter()
                .filter(|&(key, _)| key != held.grabbed && held.arrangement.is_moving(key))
                .collect(),
        );
    }

    pub fn is_gathering(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.origins.is_some())
    }

    pub fn gather_origins(&self) -> &[(K, Rect)] {
        self.held.as_ref().and_then(|held| held.origins.as_deref()).unwrap_or(&[])
    }

    pub fn gather_origin(&self, key: K) -> Option<Rect> {
        self.gather_origins().iter().find_map(|&(k, rect)| (k == key).then_some(rect))
    }

    pub fn gather_progress<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, scope: impl Hash, shift: Transition) -> f32 {
        let gathering = self.is_gathering();
        ctx.transition_value(
            hash_key(("grid-gather", scope)),
            f32::from(u8::from(gathering)),
            gathering.then_some(shift),
        )
    }

    pub fn ghost(&self) -> Option<(K, Rect)> {
        self.held.as_ref().map(|held| (held.grabbed, held.reorder.ghost()))
    }

    pub fn press_id(&self) -> Option<crate::PressId> {
        self.held.as_ref().map(|held| held.reorder.press_id())
    }

    pub fn contact(&self) -> Option<crate::PointerSource> {
        self.held.as_ref().map(|held| held.reorder.contact())
    }

    pub fn landing(&self, now_ns: u64) -> Option<K> {
        self.landing.filter(|&(_, until)| now_ns < until).map(|(key, _)| key)
    }

    pub fn cancel(&mut self, now_ns: u64) -> bool {
        let Some(held) = self.held.take() else {
            return false;
        };
        self.landing = Some((held.grabbed, now_ns.saturating_add(LANDING_NS)));
        true
    }

    pub fn sync(&mut self, keys: &[K], ack: u64, now_ns: Option<u64>) -> bool {
        match self.reconcile_and_rebase(keys, ack, now_ns) {
            Reconciled::Cancelled => true,
            Reconciled::Ready { mut changed, .. } => {
                if let (Some(held), Some(now_ns)) = (self.held.as_mut(), now_ns)
                    && let Some((target, since)) = held.rest_before
                    && now_ns >= since.saturating_add(SLOT_REST_NS)
                {
                    held.rest_before = None;
                    if !held.arrangement.rest.is_empty() && held.arrangement.move_before(target) {
                        held.shifted = true;
                        changed = true;
                    }
                }
                changed
            }
        }
    }

    pub fn cell<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        scope: impl Hash,
        key: K,
        slot_rect: Rect,
        scroll_y: f32,
        shift: Transition,
    ) -> Rect
    where
        K: Hash,
    {
        if let Some(held) = self.held.as_ref()
            && held.arrangement.is_moving(key)
        {
            let rect = match self.gather_origin(key) {
                Some(origin) => origin.lerp(held.reorder.ghost(), self.gather_progress(ctx, &scope, shift)),
                None => held.reorder.ghost(),
            };
            return slide_rect(ctx, (&scope, key), rect.translate(0.0, scroll_y), None);
        }
        let animate = self.held.as_ref().is_some_and(|held| held.shifted || held.origins.is_some())
            || self.pending.is_pending()
            || self.landing.is_some_and(|(_, until)| ctx.now_ns() < until);
        slide_rect(ctx, (&scope, key), slot_rect, animate.then_some(shift))
    }

    fn base_order(&self, keys: &[K]) -> Vec<K> {
        match self.pending.get() {
            Some(waiting) => rebase_order(waiting, keys),
            None => keys.to_vec(),
        }
    }

    fn reconcile_and_rebase(&mut self, keys: &[K], ack: u64, now_ns: Option<u64>) -> Reconciled<K> {
        let old_pending = self.pending.get().cloned();
        let cleared = self.pending.reconcile(ack);
        let mut changed = false;
        if cleared {
            let reordered = old_pending.as_deref().is_some_and(|waiting| rebase_order(waiting, keys) != keys);
            if reordered && self.held.is_none() {
                self.landing = now_ns.and_then(|now| {
                    let (key, _) = self.landing?;
                    Some((key, now.saturating_add(LANDING_NS)))
                });
            }
            changed = reordered;
        } else if let Some(waiting) = self.pending.get_mut() {
            let rebased = rebase_order(waiting, keys);
            if *waiting != rebased {
                *waiting = rebased;
                changed = true;
            }
        }
        let base = self.base_order(keys);
        if let Some(held) = self.held.as_mut() {
            let before_order = held.arrangement.order();
            if !held.arrangement.rebase(&base, held.grabbed) {
                let grabbed = held.grabbed;
                self.held = None;
                self.landing = now_ns.map(|now| (grabbed, now.saturating_add(LANDING_NS)));
                return Reconciled::Cancelled;
            }
            if held.arrangement.order() != before_order {
                changed = true;
            }
            if held.arrangement.moving().len() <= 1 {
                held.origins = None;
            } else if let Some(origins) = held.origins.as_mut() {
                origins.retain(|&(key, _)| held.arrangement.is_moving(key));
            }
            if let Some((Some(target), _)) = held.rest_before
                && !held.arrangement.rest.contains(&target)
            {
                held.rest_before = None;
            }
        }
        Reconciled::Ready { base, changed }
    }

    fn apply_hit<T>(
        held: &mut HeldGridDrag<K>,
        hit: GridHit<K, T>,
        now_ns: u64,
        update: &mut Update<GridStep<K, T>>,
    ) -> bool {
        match held.reorder.spring_over(if let GridHit::Opens { key, .. } = hit { Some(key) } else { None }, now_ns) {
            SpringLoad::Idle => {}
            SpringLoad::Due(due) => *update = std::mem::take(update).with_pointer_tick(due),
            SpringLoad::Open => update.push_intent(GridStep::Open),
        }
        match hit {
            GridHit::Before(target) => {
                held.rest_before = None;
                if !held.arrangement.rest.is_empty() && held.arrangement.move_before(target) {
                    held.shifted = true;
                    update.push_intent(GridStep::Moved);
                    true
                } else {
                    false
                }
            }
            GridHit::RestBefore(target) => {
                if held.arrangement.rest.is_empty() || held.arrangement.before() == target {
                    held.rest_before = None;
                    return false;
                }
                match held.rest_before {
                    Some((resting, since)) if resting == target => {
                        let due = since.saturating_add(SLOT_REST_NS);
                        if now_ns >= due {
                            held.rest_before = None;
                            if held.arrangement.move_before(target) {
                                held.shifted = true;
                                update.push_intent(GridStep::Moved);
                                return true;
                            }
                        } else {
                            *update = std::mem::take(update).with_pointer_tick(due);
                        }
                    }
                    _ => {
                        held.rest_before = Some((target, now_ns));
                        *update = std::mem::take(update).with_pointer_tick(now_ns.saturating_add(SLOT_REST_NS));
                    }
                }
                false
            }
            GridHit::Target(_) | GridHit::Opens { .. } | GridHit::Keep | GridHit::Outside => {
                held.rest_before = None;
                false
            }
        }
    }

    fn edge_scroll_step<T>(
        held: &mut HeldGridDrag<K>,
        now_ns: u64,
        scroll: &mut Option<(&mut ScrollView, ScrollBinding)>,
        update: &mut Update<GridStep<K, T>>,
    ) -> bool {
        let Some((view, binding)) = scroll.as_mut() else { return false };
        let delta = held.reorder.edge_scroll(binding.viewport_rect, now_ns);
        let prev = view.presented_offset_y();
        let next = (prev + delta).clamp(0.0, binding.max_scroll_y);
        let scrolled = (next - prev).abs() > f32::EPSILON;
        if scrolled {
            view.apply_offset(next, binding.max_scroll_y, update);
        }
        if let Some(due) = held.reorder.edge_scroll_due(binding.viewport_rect, next, binding.max_scroll_y, now_ns) {
            *update = std::mem::take(update).with_pointer_tick(due);
        }
        scrolled
    }

    pub fn step<T>(
        &mut self,
        event: GridEvent<'_, K>,
        keys: &[K],
        ack: u64,
        mut scroll: Option<(&mut ScrollView, ScrollBinding)>,
        locate: impl FnOnce([f32; 2], f32, &Arrangement<K>) -> GridHit<K, T>,
    ) -> Update<GridStep<K, T>> {
        let event_now = match event {
            GridEvent::Lift { event, .. } | GridEvent::Pointer(event) => event.now_ns,
        };
        let base = match self.reconcile_and_rebase(keys, ack, Some(event_now)) {
            Reconciled::Cancelled => {
                return Update::intent(GridStep::Cancelled).with_consumed(true).with_release().with_rebuild();
            }
            Reconciled::Ready { base, .. } => base,
        };
        let scroll_y = |scroll: &Option<(&mut ScrollView, ScrollBinding)>| {
            scroll.as_ref().map_or(0.0, |(view, _)| view.presented_offset_y())
        };
        match event {
            GridEvent::Lift { key, moving, grab, event } => {
                if self.held.is_some() {
                    return Update::ignored();
                }
                let Some(arrangement) = Arrangement::lift(&base, moving, key) else {
                    return Update::ignored();
                };
                self.landing = None;
                self.held = Some(HeldGridDrag {
                    reorder: ReorderDrag::pickup(key, event, grab),
                    arrangement,
                    grabbed: key,
                    shifted: false,
                    rest_before: None,
                    origins: None,
                });
                Update::consumed().with_capture().veto_tap().with_rebuild()
            }
            GridEvent::Pointer(event) => {
                let Some(held) = self.held.as_mut() else {
                    return Update::ignored();
                };
                let tracked = held.reorder.track(event, || 0);
                if !tracked.consumed {
                    return Update::ignored();
                }
                let step = tracked.intents_iter().next().copied();
                let mut update: Update<GridStep<K, T>> = tracked.flat_map(|_| Update::consumed());
                match step {
                    Some(ReorderStep::Moved(pos)) => {
                        let held = self.held.as_mut().unwrap();
                        Self::edge_scroll_step(held, event.now_ns, &mut scroll, &mut update);
                        let hit = locate(pos, scroll_y(&scroll), &held.arrangement);
                        Self::apply_hit(held, hit, event.now_ns, &mut update);
                        update.with_consumed(true).with_rebuild()
                    }
                    Some(ReorderStep::Dropped(pos)) => {
                        let mut held = self.held.take().unwrap();
                        self.landing = Some((held.grabbed, event.now_ns.saturating_add(LANDING_NS)));
                        let hit = locate(pos, scroll_y(&scroll), &held.arrangement);
                        match hit {
                            GridHit::Target(target) | GridHit::Opens { target: Some(target), .. } => {
                                update.push_intent(GridStep::Transfer { moving: held.arrangement.moving, target });
                            }
                            GridHit::Outside | GridHit::Opens { target: None, .. } => {
                                update.push_intent(GridStep::Cancelled);
                            }
                            GridHit::Before(_) | GridHit::RestBefore(_) | GridHit::Keep => {
                                if let GridHit::Before(target) | GridHit::RestBefore(target) = hit
                                    && !held.arrangement.rest.is_empty()
                                    && held.arrangement.move_before(target)
                                {
                                    held.shifted = true;
                                }
                                let order = held.arrangement.order();
                                if !held.arrangement.rest.is_empty() && held.shifted && order != base {
                                    let before = held.arrangement.before();
                                    update.push_intent(GridStep::Drop { moving: held.arrangement.moving, before, order });
                                }
                            }
                        }
                        update.with_consumed(true).with_release().with_rebuild()
                    }
                    Some(ReorderStep::Cancelled) => {
                        let held = self.held.take().unwrap();
                        self.landing = Some((held.grabbed, event.now_ns.saturating_add(LANDING_NS)));
                        update.with_intent(GridStep::Cancelled).with_consumed(true).with_release().with_rebuild()
                    }
                    None => update.with_consumed(true),
                }
            }
        }
    }
}

fn rebase_order<K: Copy + Eq + Hash>(order: &[K], current: &[K]) -> Vec<K> {
    let live: HashSet<K> = current.iter().copied().collect();
    let mut out: Vec<K> = order.iter().copied().filter(|k| live.contains(k)).collect();
    let seen: HashSet<K> = out.iter().copied().collect();
    out.extend(current.iter().copied().filter(|k| !seen.contains(k)));
    out
}

pub fn slide_rect<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    key: impl Hash,
    target: Rect,
    transition: Option<Transition>,
) -> Rect {
    let key = hash_key(("slide-rect", key));
    Rect::new(
        ctx.transition_value((key, 0u8), target.x, transition),
        ctx.transition_value((key, 1u8), target.y, transition),
        ctx.transition_value((key, 2u8), target.width, transition),
        ctx.transition_value((key, 3u8), target.height, transition),
    )
}

#[cfg(test)]
mod tests {
    use ctk_scene::{Color, Rect, TransformTree};

    use super::*;
    use crate::component::{BuildInputs, Component, Components, ScrollView};
    use crate::dispatch::{MouseButton, PointerPhase, ScrollInput};
    use crate::layout::Grid;
    use crate::style::MotionTokens;
    use crate::tree::StableTransformPool;
    use crate::widget::{ScrollAreaKey, ScrollBinding};
    use crate::{GestureAxis, SceneAssembly, ScrollSpec};

    const VP: [f32; 2] = [320.0, 200.0];

    fn cell_locator(
        grid: Grid,
        width: f32,
        count: usize,
        origin: [f32; 2],
        viewport: Rect,
        fixed_tail: bool,
    ) -> impl Fn([f32; 2], f32, &Arrangement<u32>) -> GridHit<u32, u32> {
        move |pos, scroll_y, arr| {
            if !viewport.contains(pos) {
                return GridHit::Outside;
            }
            let total = count + usize::from(fixed_tail);
            let local = [pos[0] - origin[0], pos[1] - (origin[1] - scroll_y)];
            match grid.slot_at(width, local, total) {
                Some(slot) if fixed_tail && slot == count => GridHit::Before(None),
                Some(slot) => GridHit::Before(arr.before_for_slot(slot)),
                None => GridHit::Keep,
            }
        }
    }

    fn grid_cell(grid: Grid, width: f32, origin: [f32; 2], index: usize) -> Rect {
        grid.cell(width, index).translate(origin[0], origin[1])
    }

    fn mouse(phase: PointerPhase, pos: [f32; 2], now_ns: u64) -> PointerEvent {
        PointerEvent::mouse(MouseButton::Primary, phase, pos, VP, now_ns)
    }

    #[test]
    fn second_contact_is_ignored_including_cancel_and_leave() {
        let keys = [1u32, 2, 3];
        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let loc = cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false);
        let mut drag = GridDrag::new();
        let down = PointerEvent::touch(1, PointerPhase::Down, [40.0, 35.0], VP, 0);
        let u = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &down }, &keys, 0, None, &loc);
        assert!(u.consumed && u.tap_vetoed);

        for ev in [
            PointerEvent::touch(2, PointerPhase::Down, [160.0, 35.0], VP, 10),
            PointerEvent::touch(2, PointerPhase::Move, [260.0, 35.0], VP, 20),
            PointerEvent::touch(2, PointerPhase::Cancel, [260.0, 35.0], VP, 30),
            PointerEvent::mouse(MouseButton::Primary, PointerPhase::Leave, [260.0, 35.0], VP, 40),
            PointerEvent::pen(1, PointerPhase::Down, [160.0, 35.0], VP, 50),
        ] {
            let out = drag.step(GridEvent::Pointer(&ev), &keys, 0, None, &loc);
            assert!(!out.consumed);
            assert!(drag.is_lifted(1));
        }

        let moved = drag.step(GridEvent::Pointer(&PointerEvent::touch(1, PointerPhase::Move, [260.0, 35.0], VP, 60)), &keys, 0, None, &loc);
        assert_eq!(moved.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Moved]);
        assert_eq!(drag.order(&keys), [2, 3, 1]);
    }

    #[test]
    fn model_change_before_sync_rebases_on_pointer_event_and_cancels_if_lifted_gone() {
        let grid = Grid::new(4, 50.0).gap(10.0, 10.0);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let mut drag = GridDrag::new();
        let keys = [1u32, 2, 3, 4];
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 0) }, &keys, 0, None, cell_locator(grid, 300.0, 4, [10.0, 10.0], vp, false));
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [190.0, 35.0], 10)), &keys, 0, None, cell_locator(grid, 300.0, 4, [10.0, 10.0], vp, false));
        assert_eq!(drag.order(&keys), [2, 3, 1, 4]);

        let dropped = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [190.0, 35.0], 20)), &[1, 2, 4], 0, None, cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false));
        assert_eq!(dropped.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: None, order: vec![2, 4, 1] }]);

        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 30) }, &[1, 2, 4], 0, None, cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false));
        let cancelled = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [120.0, 35.0], 40)), &[2, 4], 0, None, cell_locator(grid, 300.0, 2, [10.0, 10.0], vp, false));
        assert_eq!(cancelled.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Cancelled]);
        assert!(!drag.is_lifted(1));
        assert_eq!(drag.order(&[2, 4]), [2, 4]);
    }

    #[test]
    fn waiting_order_requires_wait_for_holds_until_ack_and_refusal_reverts_cleanly() {
        let keys = [1u32, 2, 3];
        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let loc = cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false);
        let mut drag = GridDrag::new();
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 0) }, &keys, 0, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [260.0, 35.0], 10)), &keys, 0, None, &loc);
        let dropped = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [260.0, 35.0], 20)), &keys, 0, None, &loc);
        assert_eq!(dropped.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: None, order: vec![2, 3, 1] }]);
        assert_eq!(drag.order(&keys), [1, 2, 3]);

        drag.wait_for(vec![2, 3, 1], 10);
        assert_eq!(drag.order(&keys), [2, 3, 1]);
        assert!(drag.sync(&[1, 2, 3, 4], 9, None));
        assert_eq!(drag.order(&[1, 2, 3, 4]), [2, 3, 1, 4]);

        assert!(drag.sync(&keys, 10, None));
        assert_eq!(drag.order(&keys), [1, 2, 3]);
    }

    #[test]
    fn pickup_while_waiting_starts_from_waiting_order_and_handles_late_ack_and_refusal() {
        let initial = [1u32, 2, 3];
        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let loc = cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false);

        for accepted in [true, false] {
            let mut drag = GridDrag::new();
            let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 0) }, &initial, 0, None, &loc);
            let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [160.0, 35.0], 10)), &initial, 0, None, &loc);
            let drop1 = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [160.0, 35.0], 20)), &initial, 0, None, &loc);
            assert_eq!(drop1.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: Some(3), order: vec![2, 1, 3] }]);
            drag.wait_for(vec![2, 1, 3], 1);
            assert_eq!(drag.order(&initial), [2, 1, 3]);

            let _ = drag.step(GridEvent::Lift { key: 2, moving: vec![2], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 30) }, &initial, 0, None, &loc);
            assert_eq!(drag.order(&initial), [2, 1, 3]);
            let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [260.0, 35.0], 40)), &initial, 0, None, &loc);
            assert_eq!(drag.order(&initial), [1, 3, 2]);

            let after_first: &[u32] = if accepted { &[2, 1, 3] } else { &[1, 2, 3] };
            let _ = drag.sync(after_first, 1, None);
            assert!(drag.is_lifted(2));
            assert_eq!(drag.order(after_first), [1, 3, 2]);

            let drop2 = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [260.0, 35.0], 50)), after_first, 1, None, &loc);
            assert_eq!(drop2.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![2], before: None, order: vec![1, 3, 2] }]);
            drag.wait_for(vec![1, 3, 2], 2);
            assert_eq!(drag.order(after_first), [1, 3, 2]);
            let _ = drag.sync(&[1, 3, 2], 2, None);
            assert_eq!(drag.order(&[1, 3, 2]), [1, 3, 2]);
        }
    }

    #[test]
    fn gap_fixed_tail_outside_and_starting_place_release_behave_as_specified() {
        let keys = [1u32, 2, 3];
        let grid = Grid::new(4, 50.0).gap(20.0, 10.0);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let loc = cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, true);
        let grab = grid_cell(grid, 300.0, [10.0, 10.0], 0);

        let mut drag = GridDrag::new();
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [35.0, 35.0], 0) }, &keys, 0, None, &loc);
        let same = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [35.0, 35.0], 10)), &keys, 0, None, &loc);
        assert!(same.intents_iter().next().is_none());

        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [35.0, 35.0], 20) }, &keys, 0, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [120.0, 35.0], 30)), &keys, 0, None, &loc);
        let gap_x = grid_cell(grid, 300.0, [10.0, 10.0], 1).max_x() + 5.0;
        let on_gap = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [gap_x, 35.0], 40)), &keys, 0, None, &loc);
        assert_eq!(on_gap.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: Some(3), order: vec![2, 1, 3] }]);

        let mut drag = GridDrag::new();
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [35.0, 35.0], 50) }, &keys, 0, None, &loc);
        let tail = grid_cell(grid, 300.0, [10.0, 10.0], 3);
        let over_tail = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [tail.x + 10.0, tail.y + 10.0], 60)), &keys, 0, None, &loc);
        assert_eq!(over_tail.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: None, order: vec![2, 3, 1] }]);

        let mut drag = GridDrag::new();
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [35.0, 35.0], 70) }, &keys, 0, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [120.0, 35.0], 80)), &keys, 0, None, &loc);
        let outside = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [350.0, 35.0], 90)), &keys, 0, None, &loc);
        assert_eq!(outside.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Cancelled]);
        assert_eq!(drag.order(&keys), [1, 2, 3]);
    }

    #[test]
    fn rest_before_waits_for_slot_rest_delay_but_release_commits_immediately() {
        let keys = [1u32, 2, 3];
        let mut drag = GridDrag::new();
        let grab = Rect::new(0.0, 0.0, 80.0, 50.0);
        let loc = |pos: [f32; 2], _: f32, _: &Arrangement<u32>| -> GridHit<u32, ()> {
            if pos[0] > 100.0 { GridHit::RestBefore(None) } else { GridHit::Keep }
        };
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [40.0, 25.0], 0) }, &keys, 0, None, loc);

        let mv = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [150.0, 25.0], 10_000_000)), &keys, 0, None, loc);
        assert_eq!(mv.pointer_tick, Some(10_000_000 + SLOT_REST_NS));
        assert_eq!(drag.order(&keys), [1, 2, 3]);

        let early = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [150.0, 25.0], 10_000_000 + SLOT_REST_NS - 1)), &keys, 0, None, loc);
        assert_eq!(early.pointer_tick, Some(10_000_000 + SLOT_REST_NS));
        assert_eq!(drag.order(&keys), [1, 2, 3]);

        let rested = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [150.0, 25.0], 10_000_000 + SLOT_REST_NS)), &keys, 0, None, loc);
        assert_eq!(rested.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Moved]);
        assert_eq!(drag.order(&keys), [2, 3, 1]);

        let mut quick = GridDrag::new();
        let _ = quick.step(GridEvent::Lift { key: 1, moving: vec![1], grab, event: &mouse(PointerPhase::Down, [40.0, 25.0], 0) }, &keys, 0, None, loc);
        let _ = quick.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [150.0, 25.0], 10_000_000)), &keys, 0, None, loc);
        let dropped = quick.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [150.0, 25.0], 20_000_000)), &keys, 0, None, loc);
        assert_eq!(dropped.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Drop { moving: vec![1], before: None, order: vec![2, 3, 1] }]);
    }

    #[test]
    fn lone_item_and_rtl_grid_reorder_and_transfer() {
        let mut lone = GridDrag::new();
        let grab = Rect::new(0.0, 0.0, 80.0, 50.0);
        let loc = |pos: [f32; 2], _: f32, _: &Arrangement<u32>| -> GridHit<u32, &'static str> {
            if pos[0] > 120.0 { GridHit::Target("folder") } else { GridHit::Before(None) }
        };
        let _ = lone.step(GridEvent::Lift { key: 9, moving: vec![9], grab, event: &mouse(PointerPhase::Down, [40.0, 25.0], 0) }, &[9], 0, None, loc);
        let moved = lone.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [60.0, 25.0], 10)), &[9], 0, None, loc);
        assert!(moved.intents_iter().next().is_none());
        let transfer = lone.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [140.0, 25.0], 20)), &[9], 0, None, loc);
        assert_eq!(transfer.intents_iter().cloned().collect::<Vec<_>>(), [GridStep::Transfer { moving: vec![9], target: "folder" }]);

        let grid = Grid::new(3, 50.0).gap(10.0, 10.0).rtl(true);
        let vp = Rect::new(0.0, 0.0, 320.0, 200.0);
        let loc_rtl = cell_locator(grid, 300.0, 3, [10.0, 10.0], vp, false);
        let mut rtl = GridDrag::new();
        let slot0 = grid_cell(grid, 300.0, [10.0, 10.0], 0);
        let slot2 = grid_cell(grid, 300.0, [10.0, 10.0], 2);
        assert!(slot0.x > slot2.x);
        let _ = rtl.step(GridEvent::Lift { key: 1, moving: vec![1], grab: slot0, event: &mouse(PointerPhase::Down, [slot0.x + 10.0, 35.0], 0) }, &[1, 2, 3], 0, None, &loc_rtl);
        let _ = rtl.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [slot2.x + 10.0, 35.0], 10)), &[1, 2, 3], 0, None, &loc_rtl);
        assert_eq!(rtl.order(&[1, 2, 3]), [2, 3, 1]);
    }

    #[test]
    fn nonadjacent_multi_select_release_at_origin_emits_no_drop() {
        let keys = [1u32, 2, 3, 4];
        let mut drag = GridDrag::new();
        let grab = Rect::new(0.0, 0.0, 80.0, 50.0);
        let loc = |_: [f32; 2], _: f32, _: &Arrangement<u32>| -> GridHit<u32, ()> { GridHit::Keep };
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1, 3], grab, event: &mouse(PointerPhase::Down, [40.0, 25.0], 0) }, &keys, 0, None, loc);
        let drop = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [40.0, 25.0], 10)), &keys, 0, None, loc);
        assert!(drop.intents_iter().next().is_none());
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum TestKey { Grid, Header, Popups }

    struct GridCtx {
        keys: Vec<u32>,
        ack: u64,
        viewport: [f32; 2],
        binding: Option<ScrollBinding>,
    }

    struct GridState {
        shell: crate::WindowShell<u8, u8, u32, TestKey>,
        ctx: GridCtx,
    }

    impl AsMut<crate::WindowShell<u8, u8, u32, TestKey>> for GridState {
        fn as_mut(&mut self) -> &mut crate::WindowShell<u8, u8, u32, TestKey> {
            &mut self.shell
        }
    }

    struct TestGrid {
        drag: GridDrag<u32>,
        scroll: ScrollView,
        pool: StableTransformPool<ScrollAreaKey>,
        width: f32,
        rects: Vec<(u32, Rect)>,
        drops: Vec<(Vec<u32>, Option<u32>, Vec<u32>)>,
        selection: Vec<u32>,
        opt_in_gather: bool,
    }

    impl TestGrid {
        fn new() -> Self {
            Self {
                drag: GridDrag::new(),
                scroll: ScrollView::new(ScrollAreaKey(1)),
                pool: StableTransformPool::new(),
                width: 300.0,
                rects: Vec::new(),
                drops: Vec::new(),
                selection: Vec::new(),
                opt_in_gather: false,
            }
        }

        fn grid_for(width: f32) -> Grid {
            let cols = if width >= 260.0 { 4 } else { 2 };
            Grid::new(cols, 50.0).gap(10.0, 10.0)
        }
    }

    impl Component for TestGrid {
        type Key = TestKey;
        type Target = u32;
        type Msg = ();
        type BuildCtx<'a> = GridCtx;
        type EventCtx<'a> = &'a mut GridCtx;

        fn key(&self) -> TestKey { TestKey::Grid }

        fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
            (*target == 0).then_some(ctx.binding).flatten()
        }

        fn scroll_view<'a, 'b>(&'a mut self, _: &'a mut Self::EventCtx<'b>, target: &Self::Target) -> Option<&'a mut ScrollView> {
            (*target == 0).then_some(&mut self.scroll)
        }

        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u32, TestKey>) {
            let ctx = inputs.current_frame();
            let vp = Rect::from_size(ctx.viewport);
            out.set_base_rect(vp, false);
            self.width = vp.width - 20.0;
            let grid = Self::grid_for(self.width);
            let order = self.drag.order(&ctx.keys);
            let content_h = grid.height(order.len()) + 20.0;
            let guard = out.begin_scroll(
                &self.pool,
                ScrollSpec {
                    key: self.scroll.key(),
                    viewport: vp,
                    content_height: content_h,
                    offset_y: self.scroll.offset_y(),
                    axis: GestureAxis::Vertical,
                },
                |_, _| 0u32,
            );
            let scroll_y = guard.scope.offset_y;
            self.rects.clear();
            let shift = MotionTokens::DEFAULT.list().shift;
            if self.opt_in_gather {
                let _ = self.drag.gather_progress(out, "test-grid", shift);
            }
            let landing = self.drag.landing(out.now_ns());
            let mut deferred = None;
            let mount = out.mount_id(&TestKey::Grid).unwrap();
            let paint_cell = |out: &mut PaintCtx<'_, u32, TestKey>, id: u32, painted: Rect| {
                let fill = Color::rgba(id as f32 / 16.0, 0.5, 0.5, 1.0);
                out.declare(painted).fill(fill).finish();
                out.hit_unconditional(painted, id);
                out.register_focus(crate::FocusEntry {
                    node: accesskit::NodeId(id as u64),
                    mount,
                    part_key: id as u64,
                    scope: crate::FocusScopeId::ROOT,
                    takes_text: false,
                    takes_space: true,
                    scroll_reveal: None,
                });
            };
            for (slot, &id) in order.iter().enumerate() {
                let target = grid.cell(self.width, slot).translate(10.0, 10.0);
                let painted = self.drag.cell(out, "test-grid", id, target, scroll_y, shift);
                self.rects.push((id, painted));
                if self.drag.is_lifted(id) { continue; }
                if landing == Some(id) {
                    deferred = Some((id, painted));
                    continue;
                }
                paint_cell(out, id, painted);
            }
            if let Some((id, painted)) = deferred {
                paint_cell(out, id, painted);
            }
            out.end_scroll(guard);
        }

        fn handle(
            &mut self,
            ctx: &mut Self::EventCtx<'_>,
            hit: Option<&crate::RoutedHit<u32, TestKey>>,
            hit_rect: Rect,
            input: crate::ComponentInput<'_, u32, TestKey>,
        ) -> Update<()> {
            let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            let grid = Self::grid_for(self.width);
            let vp = Rect::from_size(ev.viewport);
            let loc = cell_locator(grid, self.width, ctx.keys.len(), [10.0, 10.0], vp, false);
            let scroll = ctx.binding.map(|b| (&mut self.scroll, b));
            let mut lifted = false;
            let event = if self.drag.ghost().is_some() {
                GridEvent::Pointer(ev)
            } else if ev.phase == PointerPhase::Down {
                let Some(&id) = hit.map(|h| &h.target).filter(|&&t| t != 0) else { return Update::ignored() };
                let moving = if self.selection.contains(&id) { self.selection.clone() } else { vec![id] };
                lifted = true;
                GridEvent::Lift { key: id, moving, grab: hit_rect, event: ev }
            } else {
                return Update::ignored();
            };
            let scroll_y = scroll.as_ref().map_or(0.0, |(view, _)| view.presented_offset_y());
            let stepped = self.drag.step(event, &ctx.keys, ctx.ack, scroll, loc);
            if lifted && self.opt_in_gather {
                let origins: Vec<(u32, Rect)> = self
                    .rects
                    .iter()
                    .map(|&(key, rect)| (key, rect.translate(0.0, -scroll_y)))
                    .collect();
                self.drag.gather_from(origins);
            }
            if let Some(GridStep::Drop { moving, before, order }) = stepped.intents_iter().next().cloned() {
                self.drag.wait_for(order.clone(), ctx.ack + 1);
                self.drops.push((moving, before, order));
            }
            stepped.flat_map(|_| Update::consumed())
        }
    }

    fn grid_harness() -> (Components<TestGrid>, GridState) {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TestGrid::new());
        let state = GridState {
            shell: crate::WindowShell::new(TestKey::Header, TestKey::Popups, [0, 0, 0], ctk_scene::CornerCurve::SQUIRCLE),
            ctx: GridCtx { keys: (1..=12).collect(), ack: 0, viewport: [320.0, 120.0], binding: None },
        };
        (comps, state)
    }

    fn build_grid(comps: &mut Components<TestGrid>, state: &mut GridState, vp: [f32; 2], now_ns: u64) -> SceneAssembly<u32, TestKey> {
        state.ctx.viewport = vp;
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(&state.ctx, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
        let bindings = assembly.scroll_bindings(|t| (*t == 0).then_some(ScrollAreaKey(1)));
        state.ctx.binding = bindings.get(&ScrollAreaKey(1)).copied();
        assembly
    }

    #[test]
    fn held_contact_reaims_on_wheel_scroll() {
        let (mut comps, mut state) = grid_harness();
        let vp = [320.0, 120.0];
        let mut scene = build_grid(&mut comps, &mut state, vp, 0);
        let slot0 = comps.get(&TestKey::Grid).unwrap().rects[0].1;
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [slot0.x + 15.0, slot0.y + 15.0], vp, 10);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(down.pos, &[], Some(down.source)), &mut state, down, |s, _| &mut s.ctx);
        let mv = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [slot0.x + 45.0, 75.0], vp, 20);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(mv.pos, &[], Some(mv.source)), &mut state, mv, |s, _| &mut s.ctx);
        scene = build_grid(&mut comps, &mut state, vp, 20);
        assert!(comps.next_timer_ns().is_none());

        let before = comps.get(&TestKey::Grid).unwrap().drag.order(&state.ctx.keys);
        let _ = crate::dispatch_wheel(&mut comps, &mut state, &scene.hits, &ScrollInput::new([slot0.x + 45.0, 75.0], [0.0, 120.0], 30), &[], |s, _| &mut s.ctx);
        let due = comps.next_timer_ns().expect("wheel scroll during drag arms a re-aim tick");
        let reaim = comps.take_held_pointer(due).expect("re-aim move is delivered");
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(reaim.pos, &[], Some(reaim.source)), &mut state, reaim, |s, _| &mut s.ctx);
        assert_ne!(comps.get(&TestKey::Grid).unwrap().drag.order(&state.ctx.keys), before);
    }

    #[test]
    fn held_contact_reaims_on_layout_resize() {
        let (mut comps, mut state) = grid_harness();
        let wide = [320.0, 120.0];
        let narrow = [200.0, 120.0];
        let scene = build_grid(&mut comps, &mut state, wide, 0);
        let slot0 = comps.get(&TestKey::Grid).unwrap().rects[0].1;
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [slot0.x + 15.0, slot0.y + 15.0], wide, 10);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(down.pos, &[], Some(down.source)), &mut state, down, |s, _| &mut s.ctx);
        let mv = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [150.0, 85.0], wide, 20);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(mv.pos, &[], Some(mv.source)), &mut state, mv, |s, _| &mut s.ctx);
        let _ = build_grid(&mut comps, &mut state, wide, 20);
        assert!(comps.next_timer_ns().is_none());

        let before = comps.get(&TestKey::Grid).unwrap().drag.order(&state.ctx.keys);
        let scene = build_grid(&mut comps, &mut state, narrow, 40);
        let due = comps.next_timer_ns().expect("resize during drag arms a re-aim tick");
        let reaim = comps.take_held_pointer(due).expect("resize re-aim move is delivered");
        assert_eq!(reaim.viewport, narrow);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(reaim.pos, &[], Some(reaim.source)), &mut state, reaim, |s, _| &mut s.ctx);
        assert_ne!(comps.get(&TestKey::Grid).unwrap().drag.order(&state.ctx.keys), before);
    }

    #[test]
    fn held_slider_gets_no_extra_moves_when_panel_rebuilds() {
        struct SliderCtx { value: f32 }
        struct SliderState {
            shell: crate::WindowShell<u8, u8, u32, TestKey>,
            ctx: SliderCtx,
        }
        impl AsMut<crate::WindowShell<u8, u8, u32, TestKey>> for SliderState {
            fn as_mut(&mut self) -> &mut crate::WindowShell<u8, u8, u32, TestKey> { &mut self.shell }
        }
        struct TestSlider { moves: usize }
        impl Component for TestSlider {
            type Key = TestKey;
            type Target = u32;
            type Msg = ();
            type BuildCtx<'a> = SliderCtx;
            type EventCtx<'a> = &'a mut SliderCtx;
            fn key(&self) -> TestKey { TestKey::Grid }
            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u32, TestKey>) {
                let value = inputs.current_frame().value;
                let panel = Rect::new(0.0, 0.0, 240.0, 80.0);
                out.set_base_rect(panel, false);
                out.declare(Rect::new(10.0, 30.0, 220.0 * value, 20.0)).fill(Color::WHITE).finish();
                out.hit_unconditional(panel, 1);
            }
            fn handle(
                &mut self,
                ctx: &mut Self::EventCtx<'_>,
                _: Option<&crate::RoutedHit<u32, TestKey>>,
                _: Rect,
                input: crate::ComponentInput<'_, u32, TestKey>,
            ) -> Update<()> {
                let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                match ev.phase {
                    PointerPhase::Down => Update::consumed().with_capture(),
                    PointerPhase::Move => {
                        self.moves += 1;
                        ctx.value = (ev.pos[0] / 240.0).clamp(0.0, 1.0);
                        Update::consumed().with_rebuild()
                    }
                    PointerPhase::Up | PointerPhase::Cancel => Update::consumed().with_release(),
                    PointerPhase::Leave => Update::ignored(),
                }
            }
        }

        let vp = [240.0, 80.0];
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TestSlider { moves: 0 });
        let mut state = SliderState {
            shell: crate::WindowShell::new(TestKey::Header, TestKey::Popups, [0, 0, 0], ctk_scene::CornerCurve::SQUIRCLE),
            ctx: SliderCtx { value: 0.25 },
        };
        let build = |comps: &mut Components<TestSlider>, state: &SliderState, now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&state.ctx, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            assembly
        };
        let scene = build(&mut comps, &state, 0);
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [60.0, 40.0], vp, 10);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(down.pos, &[], Some(down.source)), &mut state, down, |s, _| &mut s.ctx);
        let mv = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [120.0, 40.0], vp, 20);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(mv.pos, &[], Some(mv.source)), &mut state, mv, |s, _| &mut s.ctx);
        assert_eq!(comps.get(&TestKey::Grid).unwrap().moves, 1);

        for step in 1..=3 {
            state.ctx.value = 0.25 + step as f32 * 0.15;
            let _ = build(&mut comps, &state, 20 + step * 16_000_000);
            assert!(comps.next_timer_ns().is_none(), "rebuilding a held slider panel must not arm extra moves");
            assert!(comps.take_held_pointer(1_000_000_000).is_none());
        }
        assert_eq!(comps.get(&TestKey::Grid).unwrap().moves, 1);
    }

    #[test]
    fn landing_glides_above_neighbors_preserving_hit_and_focus_order_and_post_drag_resize_snaps() {
        let (mut comps, mut state) = grid_harness();
        let wide = [320.0, 120.0];
        let narrow = [200.0, 120.0];
        let scene = build_grid(&mut comps, &mut state, wide, 0);
        let slot0 = comps.get(&TestKey::Grid).unwrap().rects[0].1;
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [slot0.x + 15.0, slot0.y + 15.0], wide, 10_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(down.pos, &[], Some(down.source)), &mut state, down, |s, _| &mut s.ctx);
        let mv = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [150.0, 35.0], wide, 20_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(mv.pos, &[], Some(mv.source)), &mut state, mv, |s, _| &mut s.ctx);
        let scene = build_grid(&mut comps, &mut state, wide, 20_000_000);

        let ghost_before_drop = comps.get(&TestKey::Grid).unwrap().drag.ghost().unwrap().1;
        let up_ns = 50_000_000;
        let up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [150.0, 35.0], wide, up_ns);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(up.pos, &[], Some(up.source)), &mut state, up, |s, _| &mut s.ctx);
        assert_eq!(comps.get(&TestKey::Grid).unwrap().drag.landing(up_ns), Some(1));

        let landing_scene = build_grid(&mut comps, &mut state, wide, up_ns);
        let landed_start = comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        assert!((landed_start.x - ghost_before_drop.x).abs() < 1.0 && (landed_start.y - ghost_before_drop.y).abs() < 1.0);

        let dropped_order = comps.get(&TestKey::Grid).unwrap().drops[0].2.clone();
        let last_quad_r = landing_scene.list.commands.iter().rev().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::QuadSdf { fill, .. } => Some(fill[0]),
            _ => None,
        }).unwrap();
        assert!((last_quad_r - 1.0 / 16.0).abs() < 1e-4, "landing item must draw last (above neighbors)");

        let _ = build_grid(&mut comps, &mut state, wide, up_ns + 25_000_000);
        let landed_mid = comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        let target_slot = dropped_order.iter().position(|&id| id == 1).unwrap();
        let target_rect = TestGrid::grid_for(300.0).cell(300.0, target_slot).translate(10.0, 10.0);
        assert!((landed_mid.x - target_rect.x).abs() > 1.0 || (landed_mid.y - target_rect.y).abs() > 1.0);

        state.ctx.keys = dropped_order.clone();
        state.ctx.ack = 1;
        comps.get_mut(&TestKey::Grid).unwrap().drag.sync(&state.ctx.keys, state.ctx.ack, None);
        let _ = build_grid(&mut comps, &mut state, wide, up_ns + 50_000_000);
        let still_landing = comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        assert!((still_landing.x - target_rect.x).abs() > 0.5 || (still_landing.y - target_rect.y).abs() > 0.5, "ack lets running landing finish");

        let settled_ns = up_ns + LANDING_NS + 100_000_000;
        assert_eq!(comps.get(&TestKey::Grid).unwrap().drag.landing(settled_ns), None);
        let settled_scene = build_grid(&mut comps, &mut state, wide, settled_ns);
        let settled = comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        assert!((settled.x - target_rect.x).abs() < 0.5 && (settled.y - target_rect.y).abs() < 0.5);
        let hit_ids: Vec<u32> = settled_scene.hits.iter().map(|(_, hit)| *hit).filter(|&id| id != 0).collect();
        let focus_ids: Vec<u32> = comps.focus().entries().iter().map(|entry| entry.node.0 as u32).collect();
        assert_eq!(hit_ids, dropped_order, "settled hit order matches slot order");
        assert_eq!(focus_ids, dropped_order, "settled focus order matches slot order");

        let _ = build_grid(&mut comps, &mut state, narrow, settled_ns + 16_000_000);
        let resized_expected = TestGrid::grid_for(180.0).cell(180.0, target_slot).translate(10.0, 10.0);
        let resized_actual = comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        assert!((resized_actual.x - resized_expected.x).abs() < 0.5 && (resized_actual.y - resized_expected.y).abs() < 0.5, "post-drag resize snaps at once");

        let keys = [1u32, 2, 3];
        let mut drag = GridDrag::new();
        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
        let loc = cell_locator(grid, 300.0, 3, [10.0, 10.0], Rect::new(0.0, 0.0, 320.0, 200.0), false);
        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 100) }, &keys, 0, None, &loc);
        assert!(drag.cancel(500));
        assert_eq!(drag.landing(500), Some(1));
        assert_eq!(drag.landing(500 + LANDING_NS), None);

        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 1000) }, &keys, 0, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [260.0, 35.0], 1010)), &keys, 0, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [260.0, 35.0], 1020)), &keys, 0, None, &loc);
        drag.wait_for(vec![2, 3, 1], 1);
        assert!(drag.sync(&keys, 1, Some(5_000_000_000)));
        assert_eq!(drag.landing(5_000_000_000), Some(1));

        let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: grid_cell(grid, 300.0, [10.0, 10.0], 0), event: &mouse(PointerPhase::Down, [40.0, 35.0], 6_000_000_000) }, &keys, 1, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Move, [260.0, 35.0], 6_000_000_010)), &keys, 1, None, &loc);
        let _ = drag.step(GridEvent::Pointer(&mouse(PointerPhase::Up, [260.0, 35.0], 6_000_000_020)), &keys, 1, None, &loc);
        drag.wait_for(vec![2, 3, 1], 2);
        assert!(drag.sync(&keys, 2, None));
        assert_eq!(drag.landing(6_000_000_020), None, "refusal without time places at once");
    }

    #[test]
    fn mouse_edge_scroll_continues_when_touch_drags_a_slider_and_lifts() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        enum DualKey { Grid, Slider, Header, Popups }

        struct DualCtx {
            keys: Vec<u32>,
            binding: Option<ScrollBinding>,
            slider_value: f32,
        }

        struct DualState {
            shell: crate::WindowShell<u8, u8, u32, DualKey>,
            ctx: DualCtx,
        }

        impl AsMut<crate::WindowShell<u8, u8, u32, DualKey>> for DualState {
            fn as_mut(&mut self) -> &mut crate::WindowShell<u8, u8, u32, DualKey> { &mut self.shell }
        }

        struct DualGrid {
            drag: GridDrag<u32>,
            scroll: ScrollView,
            pool: StableTransformPool<ScrollAreaKey>,
        }

        enum DualComp {
            Grid(Box<DualGrid>),
            Slider,
        }

        impl Component for DualComp {
            type Key = DualKey;
            type Target = u32;
            type Msg = ();
            type BuildCtx<'a> = DualCtx;
            type EventCtx<'a> = &'a mut DualCtx;

            fn key(&self) -> DualKey {
                match self {
                    Self::Grid(_) => DualKey::Grid,
                    Self::Slider => DualKey::Slider,
                }
            }

            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u32, DualKey>) {
                let ctx = inputs.current_frame();
                match self {
                    Self::Grid(grid_state) => {
                        let DualGrid { drag, scroll, pool } = grid_state.as_mut();
                        let vp = Rect::new(0.0, 0.0, 260.0, 140.0);
                        out.set_base_rect(vp, false);
                        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
                        let order = drag.order(&ctx.keys);
                        let guard = out.begin_scroll(
                            pool,
                            ScrollSpec {
                                key: scroll.key(),
                                viewport: vp,
                                content_height: grid.height(order.len()) + 20.0,
                                offset_y: scroll.offset_y(),
                                axis: GestureAxis::Vertical,
                            },
                            |_, _| 0u32,
                        );
                        for (slot, &id) in order.iter().enumerate() {
                            let rect = grid.cell(240.0, slot).translate(10.0, 10.0);
                            if !drag.is_lifted(id) {
                                out.declare(rect).fill(Color::WHITE).finish();
                                out.hit_unconditional(rect, id);
                            }
                        }
                        out.end_scroll(guard);
                    }
                    Self::Slider => {
                        let panel = Rect::new(280.0, 0.0, 120.0, 140.0);
                        out.set_base_rect(panel, false);
                        out.declare(panel).fill(Color::WHITE).finish();
                        out.hit_unconditional(panel, 999);
                    }
                }
            }

            fn handle(
                &mut self,
                ctx: &mut Self::EventCtx<'_>,
                hit: Option<&crate::RoutedHit<u32, DualKey>>,
                hit_rect: Rect,
                input: crate::ComponentInput<'_, u32, DualKey>,
            ) -> Update<()> {
                let crate::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                match self {
                    Self::Grid(grid_state) => {
                        let DualGrid { drag, scroll, .. } = grid_state.as_mut();
                        let vp = Rect::new(0.0, 0.0, 260.0, 140.0);
                        let grid = Grid::new(3, 50.0).gap(10.0, 10.0);
                        let loc = cell_locator(grid, 240.0, ctx.keys.len(), [10.0, 10.0], vp, false);
                        let binding = ctx.binding.map(|b| (scroll, b));
                        let event = if drag.ghost().is_some() {
                            GridEvent::Pointer(ev)
                        } else if ev.phase == PointerPhase::Down {
                            let Some(&id) = hit.map(|h| &h.target).filter(|&&t| t != 0) else { return Update::ignored() };
                            GridEvent::Lift { key: id, moving: vec![id], grab: hit_rect, event: ev }
                        } else {
                            return Update::ignored();
                        };
                        drag.step(event, &ctx.keys, 0, binding, loc).flat_map(|_| Update::consumed())
                    }
                    Self::Slider => match ev.phase {
                        PointerPhase::Down => Update::consumed().with_capture(),
                        PointerPhase::Move => {
                            ctx.slider_value = ((ev.pos[0] - 280.0) / 120.0).clamp(0.0, 1.0);
                            Update::consumed().with_rebuild()
                        }
                        PointerPhase::Up | PointerPhase::Cancel => Update::consumed().with_release(),
                        PointerPhase::Leave => Update::ignored(),
                    },
                }
            }
        }

        let vp = [400.0, 140.0];
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DualComp::Grid(Box::new(DualGrid {
            drag: GridDrag::new(),
            scroll: ScrollView::new(ScrollAreaKey(1)),
            pool: StableTransformPool::new(),
        })));
        comps.push(DualComp::Slider);
        let mut state = DualState {
            shell: crate::WindowShell::new(DualKey::Header, DualKey::Popups, [0, 0, 0], ctk_scene::CornerCurve::SQUIRCLE),
            ctx: DualCtx { keys: (1..=30).collect(), binding: None, slider_value: 0.0 },
        };
        let build = |comps: &mut Components<DualComp>, state: &mut DualState, now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&state.ctx, (vp, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let bindings = assembly.scroll_bindings(|t| (*t == 0).then_some(ScrollAreaKey(1)));
            state.ctx.binding = bindings.get(&ScrollAreaKey(1)).copied();
            assembly
        };

        let scene = build(&mut comps, &mut state, 0);
        let m_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 30.0], vp, 10_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(m_down.pos, &[], Some(m_down.source)), &mut state, m_down, |s, _| &mut s.ctx);
        let m_edge = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [40.0, 136.0], vp, 20_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(m_edge.pos, &[], Some(m_edge.source)), &mut state, m_edge, |s, _| &mut s.ctx);
        let _ = comps.next_timer_ns().expect("mouse at bottom edge schedules edge-scroll tick");

        let t_down = PointerEvent::touch(1, PointerPhase::Down, [310.0, 70.0], vp, 25_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(t_down.pos, &[], Some(t_down.source)), &mut state, t_down, |s, _| &mut s.ctx);
        let t_move = PointerEvent::touch(1, PointerPhase::Move, [360.0, 70.0], vp, 30_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(t_move.pos, &[], Some(t_move.source)), &mut state, t_move, |s, _| &mut s.ctx);
        let t_up = PointerEvent::touch(1, PointerPhase::Up, [360.0, 70.0], vp, 32_000_000);
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(t_up.pos, &[], Some(t_up.source)), &mut state, t_up, |s, _| &mut s.ctx);

        let due = comps.next_timer_ns().expect("touch lift on slider must not cancel mouse edge-scroll tick");
        let tick = comps.take_held_pointer(due).expect("mouse held tick fires after touch lift");
        assert_eq!(tick.source, crate::PointerSource::Mouse { button: MouseButton::Primary });
        let _ = crate::dispatch_pointer_event(&mut comps, scene.hits.resolve_press(tick.pos, &[], Some(tick.source)), &mut state, tick, |s, _| &mut s.ctx);
        let scroll_after = match comps.get(&DualKey::Grid).unwrap() {
            DualComp::Grid(grid_state) => grid_state.scroll.offset_y(),
            DualComp::Slider => 0.0,
        };
        assert!(scroll_after > 0.0, "mouse edge scroll keeps advancing after touch drags slider and lifts");
        assert!(comps.next_timer_ns().is_some(), "edge scroll continues scheduling ticks");
    }

    #[test]
    fn large_grid_rebase_and_visible_slot_lookup_scale_linearly_not_quadratically() {
        use std::cell::Cell;

        thread_local! {
            static OPS: Cell<usize> = const { Cell::new(0) };
        }

        #[derive(Clone, Copy, Debug)]
        struct Counted(u32);

        impl PartialEq for Counted {
            fn eq(&self, other: &Self) -> bool {
                OPS.with(|ops| ops.set(ops.get() + 1));
                self.0 == other.0
            }
        }
        impl Eq for Counted {}
        impl Hash for Counted {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                OPS.with(|ops| ops.set(ops.get() + 1));
                self.0.hash(state);
            }
        }

        let n = 1_000u32;
        let keys: Vec<Counted> = (0..n).map(Counted).collect();
        let reversed: Vec<Counted> = (0..n).rev().map(Counted).collect();
        let moving: Vec<Counted> = (0..n).step_by(2).map(Counted).collect();

        OPS.with(|ops| ops.set(0));
        let rebased = rebase_order(&reversed, &keys);
        let rebase_ops = OPS.with(Cell::get);
        assert_eq!(rebased.len(), n as usize);
        assert!(rebase_ops < 15 * n as usize, "rebase_order must stay O(n), used {rebase_ops} ops for {n} items");

        OPS.with(|ops| ops.set(0));
        let mut arr = Arrangement::lift(&keys, moving, Counted(0)).unwrap();
        let lift_ops = OPS.with(Cell::get);
        assert!(lift_ops < 15 * n as usize, "Arrangement::lift must stay O(n), used {lift_ops} ops for {n} items");

        let subset: Vec<Counted> = (0..n).filter(|i| i % 3 != 1).map(Counted).collect();
        OPS.with(|ops| ops.set(0));
        assert!(arr.rebase(&subset, Counted(0)));
        let arr_rebase_ops = OPS.with(Cell::get);
        assert!(arr_rebase_ops < 15 * n as usize, "Arrangement::rebase must stay O(n), used {arr_rebase_ops} ops for {n} items");

        let mut drag = GridDrag::new();
        drag.wait_for(reversed, 1);
        OPS.with(|ops| ops.set(0));
        for slot in 0..16 {
            let _ = drag.slot_at(&keys, slot);
        }
        assert_eq!(OPS.with(Cell::get), 0, "visible slot lookup does zero key comparisons");
    }

    #[test]
    fn a_held_card_opens_the_target_it_rests_on_and_a_release_or_cancel_never_does() {
        let keys = [1u32, 2, 3];
        let over = |pos: [f32; 2], _: f32, _: &Arrangement<u32>| match pos[0] {
            x if x < 100. => GridHit::Keep,
            x => GridHit::Opens { target: (x < 200.).then_some(x as u32), key: x as u64 },
        };
        let lifted = || {
            let mut drag = GridDrag::new();
            let _ = drag.step(GridEvent::Lift { key: 1, moving: vec![1], grab: Rect::new(0., 0., 50., 50.), event: &mouse(PointerPhase::Down, [10., 10.], 0) }, &keys, 0, None, over);
            drag
        };
        let steps = |drag: &mut GridDrag<u32>, phase, x, now_ns| {
            let update = drag.step(GridEvent::Pointer(&mouse(phase, [x, 10.], now_ns)), &keys, 0, None, over);
            (update.intents_iter().cloned().collect::<Vec<_>>(), update.pointer_tick)
        };
        let late = 9 * crate::SPRING_LOAD_NS;
        let mut drag = lifted();
        assert_eq!(steps(&mut drag, PointerPhase::Move, 120., 10).1, Some(10 + crate::SPRING_LOAD_NS));
        assert!(steps(&mut drag, PointerPhase::Move, 120., 10 + crate::SPRING_LOAD_NS).0.contains(&GridStep::Open));
        assert!(!steps(&mut drag, PointerPhase::Move, 120., late).0.contains(&GridStep::Open));
        assert_eq!(steps(&mut drag, PointerPhase::Up, 120., late + 1).0, [GridStep::Transfer { moving: vec![1], target: 120 }]);
        for (phase, last) in [(PointerPhase::Up, GridStep::Transfer { moving: vec![1], target: 120 }), (PointerPhase::Cancel, GridStep::Cancelled)] {
            let mut drag = lifted();
            let _ = steps(&mut drag, PointerPhase::Move, 120., 10);
            assert_eq!(steps(&mut drag, phase, 120., late).0, [last]);
        }
        let mut drag = lifted();
        let _ = steps(&mut drag, PointerPhase::Move, 220., 10);
        assert!(steps(&mut drag, PointerPhase::Move, 220., 10 + crate::SPRING_LOAD_NS).0.contains(&GridStep::Open));
        assert_eq!(steps(&mut drag, PointerPhase::Up, 220., late).0, [GridStep::Cancelled], "a target that only opens takes nothing");
    }

    #[test]
    fn locate_grid_rejects_points_outside_visible_viewport_and_maps_slots_and_trailing() {
        let grid = crate::Grid::responsive_clamped(320.0, 1.0, 3, 3, 10.0, 100.0).gap(10.0, 10.0);
        let bounds = Rect::new(20.0, 50.0, 320.0, grid.height(7));
        let viewport = Rect::new(20.0, 120.0, 320.0, 220.0);
        let keys = [1u64, 2, 3, 4, 5, 6];
        let arr = Arrangement::lift(&keys, vec![4], 4).unwrap();
        let scroll_y = 110.0;

        let hidden_row0 = [70.0, 80.0];
        assert_eq!(
            locate_grid(&grid, bounds, viewport, keys.len(), true, hidden_row0, scroll_y, &arr),
            GridHit::Outside
        );

        let visible_slot3 = [70.0, 140.0];
        assert_eq!(
            locate_grid(&grid, bounds, viewport, keys.len(), true, visible_slot3, scroll_y, &arr),
            GridHit::Before(arr.before_for_slot(3))
        );

        let gutter = [125.0, 140.0];
        assert_eq!(
            locate_grid(&grid, bounds, viewport, keys.len(), true, gutter, scroll_y, &arr),
            GridHit::Keep
        );

        let trailing_slot6 = [70.0, 210.0];
        assert_eq!(
            locate_grid(&grid, bounds, viewport, keys.len(), true, trailing_slot6, scroll_y, &arr),
            GridHit::Before(None)
        );
    }

    #[test]
    fn gather_motion_lerps_tracks_pointer_resumes_halfway_drop_and_preserves_non_opt_in() {
        let (vp, shift) = ([320.0, 200.0], MotionTokens::DEFAULT.list().shift);
        let rect_of = |comps: &Components<TestGrid>, id: u32| comps.get(&TestKey::Grid).unwrap().rects.iter().find(|(k, _)| *k == id).unwrap().1;
        let near = |a: Rect, b: Rect, eps: f32| (a.x - b.x).abs() <= eps && (a.y - b.y).abs() <= eps && (a.width - b.width).abs() <= eps && (a.height - b.height).abs() <= eps;
        let send = |comps: &mut Components<TestGrid>, state: &mut GridState, scene: &SceneAssembly<u32, TestKey>, phase, pos, ns| {
            let ev = PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, ns);
            let _ = crate::dispatch_pointer_event(comps, scene.hits.resolve_press(ev.pos, &[], Some(ev.source)), state, ev, |s, _| &mut s.ctx);
        };
        let setup = |opt_in: bool| {
            let (mut comps, mut state) = grid_harness();
            let g = comps.get_mut(&TestKey::Grid).unwrap();
            (g.selection, g.opt_in_gather) = (vec![1, 3, 6], opt_in);
            let scene = build_grid(&mut comps, &mut state, vp, 0);
            (comps, state, scene)
        };

        let (mut comps, mut state, scene) = setup(true);
        let [orig1, orig2, orig3, orig6] = [1, 2, 3, 6].map(|id| rect_of(&comps, id));
        let (lift_ns, grab_pt, drop_ns, drop_pt) = (100_000_000u64, [orig1.x + 15.0, orig1.y + 15.0], 170_000_000u64, [orig6.x + 15.0, orig6.y + 15.0]);
        send(&mut comps, &mut state, &scene, PointerPhase::Down, grab_pt, lift_ns);
        let _ = build_grid(&mut comps, &mut state, vp, lift_ns);
        assert!(near(rect_of(&comps, 3), orig3, 0.5) && near(rect_of(&comps, 6), orig6, 0.5) && near(rect_of(&comps, 2), orig2, 0.5));

        let _ = build_grid(&mut comps, &mut state, vp, lift_ns + 48_000_000);
        let (p48, ghost0) = (shift.curve.sample(48.0 / 140.0), comps.get(&TestKey::Grid).unwrap().drag.ghost().unwrap().1);
        assert!(near(rect_of(&comps, 3), orig3.lerp(ghost0, p48), 1.0) && near(rect_of(&comps, 6), orig6.lerp(ghost0, p48), 1.0) && rect_of(&comps, 2).x > orig2.x + 1.0);

        send(&mut comps, &mut state, &scene, PointerPhase::Move, drop_pt, drop_ns);
        let _ = build_grid(&mut comps, &mut state, vp, drop_ns);
        let (p70, ghost1, mid_3) = (shift.curve.sample(70.0 / 140.0), comps.get(&TestKey::Grid).unwrap().drag.ghost().unwrap().1, rect_of(&comps, 3));
        assert!(near(mid_3, orig3.lerp(ghost1, p70), 1.0));

        send(&mut comps, &mut state, &scene, PointerPhase::Up, drop_pt, drop_ns);
        let drops = comps.get(&TestKey::Grid).unwrap().drops.clone();
        assert!(drops.len() == 1 && drops[0].0 == vec![1, 3, 6] && drops[0].2 != (1..=12).collect::<Vec<_>>());
        let _ = build_grid(&mut comps, &mut state, vp, drop_ns);
        assert!(near(rect_of(&comps, 3), mid_3, 1.0));
        (state.ctx.keys, state.ctx.ack) = (drops[0].2.clone(), state.ctx.ack + 1);
        let _ = build_grid(&mut comps, &mut state, vp, drop_ns + LANDING_NS + 50_000_000);
        assert!(!near(rect_of(&comps, 3), orig3, 2.0) && near(rect_of(&comps, 2), orig1, 0.5));

        let (mut back_c, mut back_s, back_sc) = setup(true);
        send(&mut back_c, &mut back_s, &back_sc, PointerPhase::Down, grab_pt, 10_000_000);
        let _ = build_grid(&mut back_c, &mut back_s, vp, 10_000_000 + LANDING_NS);
        send(&mut back_c, &mut back_s, &back_sc, PointerPhase::Up, grab_pt, 200_000_000);
        assert!(back_c.get(&TestKey::Grid).unwrap().drops.is_empty());

        let (mut plain_c, mut plain_s, plain_sc) = setup(false);
        let plain_orig2 = rect_of(&plain_c, 2);
        send(&mut plain_c, &mut plain_s, &plain_sc, PointerPhase::Down, grab_pt, 10_000_000);
        let _ = build_grid(&mut plain_c, &mut plain_s, vp, 10_000_000);
        let plain_ghost = plain_c.get(&TestKey::Grid).unwrap().drag.ghost().unwrap().1;
        assert!(near(rect_of(&plain_c, 3), plain_ghost, 0.5) && (rect_of(&plain_c, 2).x - plain_orig2.x).abs() > 10.0);
    }
}
