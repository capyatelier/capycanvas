use std::hash::Hash;

use ctk::{GestureIntent, GridDrag, GridEvent, GridHit, GridStep, PaintCtx, PointerEvent, PullStep, Update};
use ctk_scene::Rect;
use layer_ui::{BubbleGrab, BubblePlacement, BubblePresentation, DropSurface};

use crate::CapyTheme;
use crate::components::bubble::{BubbleBinding, BubbleInteraction};
use crate::components::layer_row::paint_layer_drag_ghost;

pub struct RowGrab<K> {
    pub row: Option<K>,
    pub label: String,
    pub rect: Rect,
    pub list: Rect,
    pub bubble: Option<BubbleGrab>,
}

pub struct RowPull<'a, D, F> {
    pub bubbles: &'a mut BubbleInteraction,
    pub live: &'a [BubblePresentation],
    pub placements: &'a [BubblePlacement],
    pub drop_at: D,
    pub next_action_seq: F,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStep<T> { Held, Open, Pulled, Dropped(T), Clicked, Ended }

impl<T> RowStep<T> {
    pub fn is_over(&self) -> bool { !matches!(self, Self::Held | Self::Open | Self::Pulled) }
}

pub struct RowDrag<K, T> {
    grab: RowGrab<K>,
    contact: ctk::PointerSource,
    origin: [f32; 2],
    point: [f32; 2],
    carried: GridDrag<K>,
    target: Option<T>,
    pulled: bool,
}

impl<K: Copy + Eq + Hash, T: Clone> RowDrag<K, T> {
    fn new(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Self {
        if let Some(bubble) = grab.bubble { bubbles.press_pull(bubble, event, grab.list); }
        Self { grab, contact: event.source, origin: event.pos, point: event.pos, carried: GridDrag::new(), target: None, pulled: false }
    }

    pub fn press(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Option<Self> {
        event.phase.starts_contact().then(|| Self::new(grab, event, bubbles))
    }

    pub fn lift(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Self {
        let mut drag = Self::new(grab, event, bubbles);
        drag.carry(event);
        drag
    }

    pub fn row(&self) -> Option<K> { self.grab.row }
    pub fn target(&self) -> Option<&T> { self.target.as_ref() }
    pub fn point(&self) -> [f32; 2] { self.point }
    pub fn is_pulled(&self) -> bool { self.pulled }
    pub fn is_carried(&self) -> bool { self.carried.ghost().is_some() }
    pub fn contact(&self) -> ctk::PointerSource { self.contact }
    pub fn holds(&self, event: &PointerEvent) -> bool { self.contact == event.source }
    pub fn set_list(&mut self, list: Rect) { self.grab.list = list; }
    pub fn is_inside(&self, event: &PointerEvent) -> bool { self.grab.list.contains(event.pos) }

    fn carry(&mut self, event: &PointerEvent) {
        if let Some(key) = self.grab.row {
            let _ = self.carried.step::<()>(GridEvent::Lift { key, moving: vec![key], grab: self.grab.rect, event }, &[key], 0, None, |_, _, _| GridHit::Keep);
        }
    }

    pub fn step<I: BubbleBinding>(
        &mut self,
        event: &PointerEvent,
        hit: GridHit<K, T>,
        carries_outside: bool,
        pull: RowPull<'_, impl Fn([f32; 2], Option<u32>) -> DropSurface, impl FnOnce() -> u64>,
    ) -> (RowStep<T>, Update<I>) {
        if !self.holds(event) || event.phase.starts_contact() { return (RowStep::Held, Update::consumed()); }
        self.point = event.pos;
        let inside = self.is_inside(event);
        let moved = self.is_carried() || self.pulled || event.moved_past(self.origin)
            || matches!(event.gesture, Some(GestureIntent::Drag(_) | GestureIntent::Hold));
        let hit = if moved && !(self.pulled && inside) { hit } else { GridHit::Outside };
        self.target = match &hit { GridHit::Target(target) | GridHit::Opens { target, .. } => Some(target.clone()), _ => None };
        let leaves = self.grab.bubble.is_some() && (self.pulled || !inside && !carries_outside);
        let lands = self.target.is_some() && event.phase.ends_contact();
        if self.target.is_some() && !self.is_carried() && (lands || !leaves) { self.carry(event); }
        if !lands && (leaves || !self.is_carried()) { self.follow(event, pull) } else { self.reorder(event, hit, pull.bubbles) }
    }

    fn reorder<I: BubbleBinding>(&mut self, event: &PointerEvent, hit: GridHit<K, T>, bubbles: &mut BubbleInteraction) -> (RowStep<T>, Update<I>) {
        let keys = self.grab.row.as_slice();
        let carried = self.carried.step(GridEvent::Pointer(event), keys, 0, None, |_, _, _| hit);
        let step = match carried.intents_iter().next() {
            Some(GridStep::Open) => RowStep::Open,
            Some(GridStep::Transfer { target, .. }) => RowStep::Dropped(target.clone()),
            _ if self.is_carried() => RowStep::Held,
            _ => RowStep::Ended,
        };
        let mut update = carried.flat_map(|_| Update::consumed());
        if step.is_over() && let Some(cancel) = bubbles.cancel_pull_intent(event.pos, event.viewport) { update.push_intent(cancel); }
        (step, update)
    }

    fn follow<I: BubbleBinding>(
        &mut self,
        event: &PointerEvent,
        pull: RowPull<'_, impl Fn([f32; 2], Option<u32>) -> DropSurface, impl FnOnce() -> u64>,
    ) -> (RowStep<T>, Update<I>) {
        let (step, update) = pull.bubbles.track_pull(event, pull.live, pull.placements, pull.drop_at, pull.next_action_seq);
        let step = match step {
            PullStep::Pulled => {
                (self.pulled, self.carried) = (true, GridDrag::new());
                RowStep::Pulled
            }
            PullStep::Pending | PullStep::Following => RowStep::Held,
            PullStep::Clicked => RowStep::Clicked,
            PullStep::Released | PullStep::Cancelled => RowStep::Ended,
        };
        (step, if self.is_carried() { update.with_rebuild() } else { update })
    }

    pub fn paint_ghost<P, O>(&self, ctx: &mut PaintCtx<'_, P, O>, theme: &CapyTheme, ghost: Rect) {
        if self.is_carried() { paint_layer_drag_ghost(ctx, theme, ghost.translate(self.point[0], self.point[1]), &self.grab.label); }
    }
}
