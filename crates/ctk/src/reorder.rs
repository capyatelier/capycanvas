use ctk_scene::{Radii, Rect, ShapeKind};

use crate::component::GestureOffers;
use crate::dispatch::{PointerEvent, PointerPhase, PointerSource, PressId};
use crate::drag::DirectDrag;
use crate::paint::{OverlayScope, PaintCtx};
use crate::style::{Border, ReorderCatalog};
use crate::update::Update;

const EDGE_SCROLL_BAND: f32 = 20.0;
const EDGE_SCROLL_OUTSIDE: f32 = 12.0;
const EDGE_SCROLL_SPEED: f32 = 240.0;
const EDGE_SCROLL_MAX_STEP_NS: u64 = 50_000_000;
const EDGE_SCROLL_TICK_NS: u64 = 16_000_000;
const INDICATOR_LINE_MAX_THICKNESS: f32 = 4.0;
pub const SPRING_LOAD_NS: u64 = 600_000_000;
pub const SLOT_REST_NS: u64 = 150_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropSlot {
    pub item: usize,
    pub after: bool,
    pub gap: usize,
    pub rect: Rect,
}

impl DropSlot {
    pub fn reorder_index(self, from: usize, len: usize) -> usize {
        reorder_index(from, self.gap, len)
    }
}

pub fn drop_slot(
    items: impl IntoIterator<Item = (usize, Rect)>,
    pos: [f32; 2],
    horizontal: bool,
) -> Option<DropSlot> {
    let (item, rect) = items.into_iter().find(|(_, r)| r.contains(pos))?;
    let after = if horizontal {
        pos[0] >= rect.x + rect.width * 0.5
    } else {
        pos[1] >= rect.y + rect.height * 0.5
    };
    Some(DropSlot { item, after, gap: item + usize::from(after), rect })
}

pub fn reorder_index(from: usize, gap: usize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let adjusted = if gap > from { gap - 1 } else { gap };
    adjusted.min(len - 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pickup { Immediate, Hold }

impl Pickup {
    pub fn offers(self) -> GestureOffers {
        match self {
            Self::Immediate => GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::Both),
            Self::Hold => GestureOffers::TAP | GestureOffers::HOLD_DRAG,
        }
    }

    pub fn lifts(self, event: &PointerEvent) -> bool {
        event.phase == PointerPhase::Down && match self {
            Self::Immediate => matches!(event.gesture, Some(contact_gestures::Intent::Drag(_) | contact_gestures::Intent::Hold)),
            Self::Hold => event.gesture == Some(contact_gestures::Intent::Hold),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullStep { Pending, Pulled, Following, Released, Clicked, Cancelled }

#[derive(Clone, Copy, Debug)]
pub struct PullOut {
    origin: [f32; 2],
    source: Rect,
    press: PressId,
    moved: bool,
    pulled: bool,
}

impl PullOut {
    pub fn press(event: &PointerEvent, source: Rect) -> Self {
        Self { origin: event.pos, source, press: event.press_or_alloc(), moved: false, pulled: false }
    }

    pub fn press_id(&self) -> PressId { self.press }
    pub fn is_pulled(&self) -> bool { self.pulled }

    pub fn track(&mut self, event: &PointerEvent) -> PullStep {
        self.track_if(event, true)
    }

    pub fn track_if(&mut self, event: &PointerEvent, can_pull: bool) -> PullStep {
        if !event.belongs_to(self.press) { return PullStep::Pending; }
        self.moved |= event.moved_past(self.origin);
        match event.phase {
            PointerPhase::Move if self.pulled => PullStep::Following,
            PointerPhase::Move if can_pull && self.moved && !self.source.contains(event.pos) => {
                self.pulled = true;
                PullStep::Pulled
            }
            PointerPhase::Down | PointerPhase::Move => PullStep::Pending,
            PointerPhase::Up if self.pulled => PullStep::Released,
            PointerPhase::Up if event.activation().is_some() => PullStep::Clicked,
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => PullStep::Cancelled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReorderStep { Moved([f32; 2]), Dropped([f32; 2]), Cancelled }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpringLoad { Idle, Due(u64), Open }

#[derive(Clone, Copy, Debug)]
pub struct ReorderDrag<S> {
    pub drag: DirectDrag<S>,
    pub grab: Rect,
    press: PressId,
    moved_ns: u64,
    rest: Option<(usize, u64)>,
    spring: Option<(u64, Option<u64>)>,
}

impl<S> ReorderDrag<S> {
    pub fn pickup(source: S, event: &PointerEvent, grab: Rect) -> Self {
        Self { drag: DirectDrag::pointer(source, event, [grab.x, grab.y]), grab, press: event.press_or_alloc(), moved_ns: event.now_ns, rest: None, spring: None }
    }

    pub fn source(&self) -> &S { &self.drag.payload }
    pub fn press_id(&self) -> PressId { self.press }
    pub fn contact(&self) -> PointerSource { self.press.source }
    pub fn press(&self) -> [f32; 2] { self.drag.origin() }
    pub fn point(&self) -> [f32; 2] { self.drag.current() }
    pub fn is_released(&self) -> bool { self.drag.is_released() }
    pub fn is_confirmed(&self, acked_seq: u64) -> bool { self.drag.is_confirmed(acked_seq) }

    pub fn ghost(&self) -> Rect {
        let [dx, dy] = self.drag.delta();
        self.grab.translate(dx, dy)
    }

    pub fn track(&mut self, event: &PointerEvent, seq: impl FnOnce() -> u64) -> Update<ReorderStep> {
        if self.drag.is_released() || !event.belongs_to(self.press) { return Update::ignored(); }
        match event.phase {
            PointerPhase::Down => Update::consumed(),
            PointerPhase::Move => {
                self.drag.move_free(event.pos, event.device_ns, event.now_ns);
                Update::intent(ReorderStep::Moved(event.pos)).with_rebuild()
            }
            PointerPhase::Up => {
                self.drag.release_free_at(event.pos, event.device_ns, event.now_ns, seq());
                Update::intent(ReorderStep::Dropped(event.pos)).with_release().with_rebuild()
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.drag.cancel(0);
                Update::intent(ReorderStep::Cancelled).with_release().with_rebuild()
            }
        }
    }

    pub fn rest_over(&mut self, slot: Option<usize>, now_ns: u64) -> Option<u64> {
        if self.rest.map(|(resting, _)| resting) == slot { return None; }
        self.rest = slot.map(|slot| (slot, now_ns));
        slot.map(|_| now_ns.saturating_add(SLOT_REST_NS))
    }

    pub fn rested_slot(&self, now_ns: u64) -> Option<usize> {
        let (slot, since) = self.rest?;
        (self.drag.is_released() || now_ns >= since.saturating_add(SLOT_REST_NS)).then_some(slot)
    }

    pub fn spring_over(&mut self, target: Option<u64>, now_ns: u64) -> SpringLoad {
        if self.spring.map(|(over, _)| over) != target { self.spring = target.map(|target| (target, Some(now_ns))); }
        let Some((_, waiting)) = self.spring.as_mut() else { return SpringLoad::Idle };
        let Some(due) = waiting.map(|since| since.saturating_add(SPRING_LOAD_NS)) else { return SpringLoad::Idle };
        if now_ns < due { return SpringLoad::Due(due); }
        *waiting = None;
        SpringLoad::Open
    }

    fn edge_direction(&self, viewport: Rect) -> f32 {
        let [x, y] = self.drag.current();
        if self.drag.is_released() || x < viewport.x || x > viewport.max_x() { return 0.0; }
        if (viewport.y - EDGE_SCROLL_OUTSIDE..viewport.y + EDGE_SCROLL_BAND).contains(&y) { -1.0 }
        else if (viewport.max_y() - EDGE_SCROLL_BAND..=viewport.max_y() + EDGE_SCROLL_OUTSIDE).contains(&y) { 1.0 }
        else { 0.0 }
    }

    pub fn edge_scroll(&mut self, viewport: Rect, now_ns: u64) -> f32 {
        let elapsed = now_ns.saturating_sub(std::mem::replace(&mut self.moved_ns, now_ns)).min(EDGE_SCROLL_MAX_STEP_NS);
        self.edge_direction(viewport) * EDGE_SCROLL_SPEED * elapsed as f32 * 1e-9
    }

    pub fn edge_scroll_due(&self, viewport: Rect, offset: f32, max_offset: f32, now_ns: u64) -> Option<u64> {
        let direction = self.edge_direction(viewport);
        let room = if direction < 0.0 { offset > 0.0 } else { direction > 0.0 && offset < max_offset };
        room.then(|| now_ns.saturating_add(EDGE_SCROLL_TICK_NS))
    }
}

pub struct PickupGhost { pub rect: Rect, pub removing: bool }

pub struct GhostScope { overlay: OverlayScope, rect: Rect, shape: ShapeKind, radii: Radii, border: Border }

impl PickupGhost {
    pub fn begin<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) -> GhostScope {
        let style = theme.reorder_style(ctx.tone);
        let radii = Radii::uniform(self.rect.width.min(self.rect.height) * 0.5 * style.corner_fit);
        let overlay = ctx.begin_overlay();
        ctx.declare(self.rect).shape(style.shape).radii(radii).fill(style.ghost_fill).shadow(style.ghost_shadow).finish();
        let border = Border::new(if self.removing { style.remove } else { style.accent }, style.ghost_border);
        GhostScope { overlay, rect: self.rect, shape: style.shape, radii, border }
    }

    pub fn paint<T, O, Th: ReorderCatalog>(
        self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, content: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect),
    ) {
        let rect = self.rect;
        let scope = self.begin(ctx, theme);
        content(ctx, rect);
        scope.end(ctx);
    }
}

impl GhostScope {
    pub fn end<T, O>(self, ctx: &mut PaintCtx<'_, T, O>) {
        ctx.declare(self.rect).shape(self.shape).radii(self.radii).border(self.border).finish();
        ctx.end_overlay(self.overlay);
    }
}

pub struct CopyBadge {
    anchor: [f32; 2],
    beside_pointer: bool,
}

impl CopyBadge {
    pub fn on_rect(rect: Rect) -> Self {
        Self { anchor: [rect.max_x(), rect.y], beside_pointer: false }
    }

    pub const fn beside_pointer(pos: [f32; 2]) -> Self {
        Self { anchor: pos, beside_pointer: true }
    }

    pub fn paint<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) -> Rect {
        let style = theme.reorder_style(ctx.tone);
        let center = if self.beside_pointer {
            [self.anchor[0] + style.copy_badge_offset[0], self.anchor[1] + style.copy_badge_offset[1]]
        } else {
            self.anchor
        };
        let size = style.copy_badge_size;
        let rect = Rect::new(center[0] - size * 0.5, center[1] - size * 0.5, size, size);
        let overlay = ctx.begin_overlay();
        ctx.declare(rect)
            .circle()
            .fill(style.copy_badge_fill)
            .border(Border::new(style.copy_badge_fg, style.copy_badge_border))
            .icon(style.copy_badge_icon, style.copy_badge_fg, Some(style.copy_badge_icon_size))
            .finish();
        ctx.end_overlay(overlay);
        rect
    }
}

pub struct RemoveTarget {
    pub rect: Rect,
    pub active: bool,
}

impl RemoveTarget {
    pub fn paint<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.reorder_style(ctx.tone);
        let (fill, border, icon_color) = if self.active {
            (style.bin_hover_fill, style.bin_hover_border, style.bin_hover_icon_color)
        } else {
            (style.bin_fill, style.bin_border, style.bin_icon_color)
        };
        ctx.declare(self.rect)
            .circle()
            .fill(fill)
            .border(border)
            .shadow(style.bin_shadow)
            .icon(style.bin_icon, icon_color, Some(style.bin_icon_size))
            .finish();
    }
}

pub struct DropIndicator { pub rect: Rect }

impl DropIndicator {
    pub fn paint<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.reorder_style(ctx.tone);
        if self.rect.width <= INDICATOR_LINE_MAX_THICKNESS || self.rect.height <= INDICATOR_LINE_MAX_THICKNESS {
            ctx.declare(self.rect).radii(Radii::ZERO).fill(style.indicator).finish();
        } else {
            self.paint_rounded(ctx, theme, Radii::uniform(style.indicator_radius));
        }
    }

    pub fn paint_rounded<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, radii: Radii) {
        let style = theme.reorder_style(ctx.tone);
        ctx.declare(self.rect).shape(style.shape).radii(radii).fill(style.indicator_fill)
            .border(Border::new(style.indicator, style.indicator_border)).finish();
    }
}

const STACK_CENTER_NUM: f32 = 3.0;
const STACK_CENTER_DEN: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackDropZone {
    pub item_rect: Rect,
}

impl StackDropZone {
    pub const fn new(item_rect: Rect) -> Self {
        Self { item_rect }
    }

    pub fn center_rect(self) -> Rect {
        let width = (self.item_rect.width * STACK_CENTER_NUM / STACK_CENTER_DEN).max(0.0);
        let height = (self.item_rect.height * STACK_CENTER_NUM / STACK_CENTER_DEN).max(0.0);
        Rect::new(
            self.item_rect.x + (self.item_rect.width - width) * 0.5,
            self.item_rect.y + (self.item_rect.height - height) * 0.5,
            width,
            height,
        )
    }

    pub fn contains(self, point: [f32; 2]) -> bool {
        self.center_rect().contains(point)
    }

    pub fn paint<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        DropIndicator { rect: self.item_rect }.paint(ctx, theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_drop_zone_matches_center_sixty_percent() {
        let zone = StackDropZone::new(Rect::new(100.0, 200.0, 200.0, 150.0));
        let center = zone.center_rect();
        assert_eq!(center, Rect::new(140.0, 230.0, 120.0, 90.0));
        assert!(zone.contains([200.0, 275.0]));
        assert!(!zone.contains([110.0, 275.0]));
        assert!(!zone.contains([200.0, 205.0]));
    }

    #[test]
    fn a_slot_counts_as_rested_once_the_pointer_stays_over_it_for_the_rest_time_or_drops_there() {
        let at = |phase, now_ns| PointerEvent::touch(1, phase, [50., 200.], [400., 600.], now_ns);
        let mut drag = ReorderDrag::pickup(0u8, &at(PointerPhase::Down, 0), Rect::new(0., 150., 100., 100.));
        assert_eq!(drag.rest_over(Some(3), 1_000), Some(1_000 + SLOT_REST_NS));
        assert_eq!(drag.rest_over(Some(3), 2_000), None);
        assert_eq!(drag.rested_slot(SLOT_REST_NS), None);
        assert_eq!(drag.rested_slot(1_000 + SLOT_REST_NS), Some(3));
        assert_eq!(drag.rest_over(Some(4), 3_000), Some(3_000 + SLOT_REST_NS));
        assert_eq!(drag.rested_slot(1_000 + SLOT_REST_NS), None);
        assert_eq!(drag.rest_over(None, 4_000), None);
        assert_eq!(drag.rested_slot(u64::MAX), None);
        assert_eq!(drag.rest_over(Some(5), 5_000), Some(5_000 + SLOT_REST_NS));
        let _ = drag.track(&at(PointerPhase::Up, 6_000), || 0);
        assert_eq!(drag.rested_slot(6_000), Some(5));
    }

    #[test]
    fn resting_over_a_target_opens_it_once_and_a_new_target_waits_again() {
        let down = PointerEvent::touch(1, PointerPhase::Down, [50., 200.], [400., 600.], 0);
        let mut drag = ReorderDrag::pickup(0u8, &down, Rect::new(0., 150., 100., 100.));
        assert_eq!(drag.spring_over(None, 500), SpringLoad::Idle);
        assert_eq!(drag.spring_over(Some(7), 1_000), SpringLoad::Due(1_000 + SPRING_LOAD_NS));
        assert_eq!(drag.spring_over(Some(7), 2_000), SpringLoad::Due(1_000 + SPRING_LOAD_NS));
        assert_eq!(drag.spring_over(Some(8), 3_000), SpringLoad::Due(3_000 + SPRING_LOAD_NS));
        assert_eq!(drag.spring_over(Some(8), 3_000 + SPRING_LOAD_NS), SpringLoad::Open);
        assert_eq!(drag.spring_over(Some(8), 9 * SPRING_LOAD_NS), SpringLoad::Idle);
        assert_eq!(drag.spring_over(None, 9 * SPRING_LOAD_NS), SpringLoad::Idle);
        assert_eq!(drag.spring_over(Some(8), 10 * SPRING_LOAD_NS), SpringLoad::Due(11 * SPRING_LOAD_NS));
    }

    #[test]
    fn drop_slot_and_reorder_index_match_remove_then_insert_semantics() {
        let rows = [
            (0, Rect::new(0.0, 0.0, 100.0, 40.0)),
            (1, Rect::new(0.0, 40.0, 100.0, 40.0)),
            (2, Rect::new(0.0, 80.0, 100.0, 40.0)),
        ];
        let above_b = drop_slot(rows, [50.0, 45.0], false).unwrap();
        assert_eq!((above_b.item, above_b.after, above_b.gap), (1, false, 1));
        assert_eq!(above_b.reorder_index(0, 3), 0);
        assert_eq!(above_b.reorder_index(2, 3), 1);

        let below_c = drop_slot(rows, [50.0, 115.0], false).unwrap();
        assert_eq!((below_c.item, below_c.after, below_c.gap), (2, true, 3));
        assert_eq!(below_c.reorder_index(0, 3), 2);
        assert_eq!(below_c.reorder_index(2, 3), 2);

        let chips = [
            (0, Rect::new(0.0, 0.0, 60.0, 28.0)),
            (1, Rect::new(60.0, 0.0, 60.0, 28.0)),
            (2, Rect::new(120.0, 0.0, 60.0, 28.0)),
        ];
        let before_c1 = drop_slot(chips, [65.0, 14.0], true).unwrap();
        assert_eq!((before_c1.item, before_c1.after, before_c1.gap), (1, false, 1));
        assert_eq!(before_c1.reorder_index(0, 3), 0);
        assert_eq!(before_c1.reorder_index(2, 3), 1);
        assert_eq!(reorder_index(0, 0, 0), 0);
    }

    #[test]
    fn cancel_or_leave_from_another_contact_does_not_end_reorder_drag() {
        let vp = [400.0, 600.0];
        let down = PointerEvent::touch(1, PointerPhase::Down, [50.0, 200.0], vp, 0);
        let mut drag = ReorderDrag::pickup(0u8, &down, Rect::new(0.0, 150.0, 100.0, 100.0));
        let other_cancel = PointerEvent::touch(2, PointerPhase::Cancel, [80.0, 220.0], vp, 10);
        assert!(!drag.track(&other_cancel, || 1).consumed);
        assert!(!drag.is_released());
        let other_leave = PointerEvent::mouse(crate::MouseButton::Primary, PointerPhase::Leave, [80.0, 220.0], vp, 20);
        assert!(!drag.track(&other_leave, || 2).consumed);
        assert!(!drag.is_released());
        let own_move = PointerEvent::touch(1, PointerPhase::Move, [90.0, 240.0], vp, 30);
        assert_eq!(drag.track(&own_move, || 3).intents_iter().copied().collect::<Vec<_>>(), [ReorderStep::Moved([90.0, 240.0])]);
        let own_cancel = PointerEvent::touch(1, PointerPhase::Cancel, [90.0, 240.0], vp, 40);
        assert_eq!(drag.track(&own_cancel, || 4).intents_iter().copied().collect::<Vec<_>>(), [ReorderStep::Cancelled]);
        assert!(drag.is_released());
    }
}
