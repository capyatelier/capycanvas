use std::hash::Hash;

use ctk::{GestureIntent, GridDrag, GridEvent, GridHit, GridStep, PaintCtx, Pickup, PointerEvent, PressId, PullStep, ScrollBinding, ScrollView, Update};
use ctk_scene::Rect;
use layer_ui::{BubbleGrab, BubblePlacement, BubblePresentation, DropSurface, ToolVariant};

use crate::CapyTheme;
use crate::components::bubble::{BubbleBinding, BubbleInteraction};
use crate::components::layer_row::paint_layer_drag_ghost;

pub fn choice_pickup(grab: BubbleGrab) -> Pickup {
    if matches!(grab, BubbleGrab::Variant { variant: ToolVariant::BrushGroup { .. } | ToolVariant::BrushSet { .. } }) {
        Pickup::Hold
    } else {
        Pickup::Immediate
    }
}

pub struct RowGrab<K> {
    pub rows: Vec<K>,
    pub label: String,
    pub rect: Rect,
    pub list: Rect,
    pub bubble: Option<BubbleGrab>,
    pub pickup: Pickup,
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
    press: PressId,
    bubble_pull: Option<PressId>,
    origin: [f32; 2],
    point: [f32; 2],
    carried: GridDrag<K>,
    target: Option<T>,
    pulled: bool,
    reorders: bool,
}

impl<K: Copy + Eq + Hash, T: Clone> RowDrag<K, T> {
    fn new(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Self {
        let reorders = grab.pickup == Pickup::Immediate || grab.pickup.lifts(event);
        let bubble_pull = grab.bubble.map(|bubble| bubbles.press_pull(bubble, event, grab.list));
        let press = bubble_pull.unwrap_or_else(|| event.press_or_alloc());
        Self { grab, press, bubble_pull, origin: event.pos, point: event.pos, carried: GridDrag::new(), target: None, pulled: false, reorders }
    }

    pub fn press(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Option<Self> {
        if !event.phase.starts_contact() { return None; }
        let mut drag = Self::new(grab, event, bubbles);
        if drag.grab.pickup == Pickup::Hold && drag.reorders { drag.carry(event); }
        Some(drag)
    }

    pub fn lift(grab: RowGrab<K>, event: &PointerEvent, bubbles: &mut BubbleInteraction) -> Self {
        let mut drag = Self::new(grab, event, bubbles);
        drag.reorders = true;
        drag.carry(event);
        drag
    }

    pub fn rows(&self) -> &[K] { &self.grab.rows }
    pub fn press_id(&self) -> PressId { self.press }
    pub fn bubble_press_id(&self) -> Option<PressId> { self.bubble_pull }
    pub fn target(&self) -> Option<&T> { self.target.as_ref() }
    pub fn point(&self) -> [f32; 2] { self.point }
    pub fn is_pulled(&self) -> bool { self.pulled }
    pub fn is_carried(&self) -> bool { self.carried.ghost().is_some() }
    pub fn holds(&self, event: &PointerEvent) -> bool { event.belongs_to(self.press) }
    pub fn set_list(&mut self, list: Rect) { self.grab.list = list; }
    pub fn is_inside(&self, event: &PointerEvent) -> bool { self.grab.list.contains(event.pos) }

    fn carry(&mut self, event: &PointerEvent) {
        if let [key, ..] = self.grab.rows[..] {
            let _ = self.carried.step::<()>(GridEvent::Lift { key, moving: self.grab.rows.clone(), grab: self.grab.rect, event }, &self.grab.rows, 0, None, |_, _, _| GridHit::Keep);
        }
    }

    pub fn step<I: BubbleBinding>(
        &mut self,
        event: &PointerEvent,
        hit: GridHit<K, T>,
        carries_outside: bool,
        scroll: Option<(&mut ScrollView, ScrollBinding)>,
        pull: RowPull<'_, impl Fn([f32; 2], Option<u32>) -> DropSurface, impl FnOnce() -> u64>,
    ) -> (RowStep<T>, Update<I>) {
        if !self.holds(event) || event.phase.starts_contact() { return (RowStep::Held, Update::consumed()); }
        self.point = event.pos;
        let inside = self.is_inside(event);
        let moved = self.is_carried() || self.pulled || event.moved_past(self.origin)
            || matches!(event.gesture, Some(GestureIntent::Drag(_) | GestureIntent::Hold));
        let hit = if moved && !(self.pulled && inside) && (!inside || self.reorders) { hit } else { GridHit::Outside };
        self.target = match &hit { GridHit::Target(target) | GridHit::Opens { target: Some(target), .. } => Some(target.clone()), _ => None };
        let leaves = self.grab.bubble.is_some() && (self.pulled || !inside && !carries_outside);
        let lands = self.target.is_some() && event.phase.ends_contact();
        if self.target.is_some() && !self.is_carried() && (lands || !leaves) { self.carry(event); }
        if !lands && (leaves || !self.is_carried()) { self.follow(event, pull) } else { self.reorder(event, hit, scroll, pull.bubbles) }
    }

    fn reorder<I: BubbleBinding>(
        &mut self, event: &PointerEvent, hit: GridHit<K, T>, scroll: Option<(&mut ScrollView, ScrollBinding)>, bubbles: &mut BubbleInteraction,
    ) -> (RowStep<T>, Update<I>) {
        let carried = self.carried.step(GridEvent::Pointer(event), &self.grab.rows, 0, scroll, |_, _, _| hit);
        let step = match carried.intents_iter().next() {
            Some(GridStep::Open) => RowStep::Open,
            Some(GridStep::Transfer { target, .. }) => RowStep::Dropped(target.clone()),
            _ if self.is_carried() => RowStep::Held,
            _ => RowStep::Ended,
        };
        let mut update = carried.flat_map(|_| Update::consumed());
        if step.is_over()
            && let Some(press) = self.bubble_pull.take()
            && let Some(cancel) = bubbles.cancel_pull_intent(press, event.pos, event.viewport)
        {
            update.push_intent(cancel);
        }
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
            PullStep::Clicked => {
                self.bubble_pull = None;
                RowStep::Clicked
            }
            PullStep::Released | PullStep::Cancelled => {
                self.bubble_pull = None;
                RowStep::Ended
            }
        };
        (step, if self.is_carried() { update.with_rebuild() } else { update })
    }

    pub fn paint_ghost<P, O>(&self, ctx: &mut PaintCtx<'_, P, O>, theme: &CapyTheme, ghost: Rect) {
        if self.is_carried() { paint_layer_drag_ghost(ctx, theme, ghost.translate(self.point[0], self.point[1]), &self.grab.label); }
    }
}
