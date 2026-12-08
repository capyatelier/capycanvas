use ctk_scene::{Radii, Rect, ShapeKind};

use crate::component::GestureOffers;
use crate::dispatch::{OptimisticDrag, PointerEvent, PointerPhase, PointerSource};
use crate::paint::{OverlayScope, PaintCtx};
use crate::style::{Border, ReorderCatalog};
use crate::update::Update;

const EDGE_SCROLL_BAND: f32 = 20.0;
const EDGE_SCROLL_OUTSIDE: f32 = 12.0;
const EDGE_SCROLL_SPEED: f32 = 240.0;
const EDGE_SCROLL_MAX_STEP_NS: u64 = 50_000_000;
const INDICATOR_LINE_MAX_THICKNESS: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pickup { Immediate, Hold }

impl Pickup {
    pub fn offers(self) -> GestureOffers {
        match self {
            Self::Immediate => GestureOffers::TAP | GestureOffers::DRAG,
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
    contact: PointerSource,
    moved: bool,
    pulled: bool,
}

impl PullOut {
    pub fn press(event: &PointerEvent, source: Rect) -> Self {
        Self { origin: event.pos, source, contact: event.source, moved: false, pulled: false }
    }

    pub fn contact(&self) -> PointerSource { self.contact }
    pub fn is_pulled(&self) -> bool { self.pulled }

    pub fn track(&mut self, event: &PointerEvent) -> PullStep {
        if event.source != self.contact { return PullStep::Pending; }
        self.moved |= event.moved_past(self.origin);
        match event.phase {
            PointerPhase::Move if self.pulled => PullStep::Following,
            PointerPhase::Move if self.moved && !self.source.contains(event.pos) => {
                self.pulled = true;
                PullStep::Pulled
            }
            PointerPhase::Down | PointerPhase::Move => PullStep::Pending,
            PointerPhase::Up if self.pulled => PullStep::Released,
            PointerPhase::Up if !self.moved => PullStep::Clicked,
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => PullStep::Cancelled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReorderStep { Moved([f32; 2]), Dropped([f32; 2]), Cancelled }

#[derive(Clone, Copy, Debug)]
pub struct ReorderDrag<S> {
    pub drag: OptimisticDrag<S>,
    pub grab: Rect,
    contact: PointerSource,
    moved_ns: u64,
}

impl<S> ReorderDrag<S> {
    pub fn pickup(source: S, event: &PointerEvent, grab: Rect) -> Self {
        Self { drag: OptimisticDrag::start(source, event.pos), grab, contact: event.source, moved_ns: event.now_ns }
    }

    pub fn source(&self) -> &S { &self.drag.kind }
    pub fn press(&self) -> [f32; 2] { self.drag.origin }
    pub fn point(&self) -> [f32; 2] { self.drag.current }
    pub fn is_released(&self) -> bool { self.drag.is_released() }

    pub fn ghost(&self) -> Rect {
        let [dx, dy] = self.drag.delta();
        self.grab.translate(dx, dy)
    }

    pub fn track(&mut self, event: &PointerEvent, seq: impl FnOnce() -> u64) -> Update<ReorderStep> {
        let terminal = matches!(event.phase, PointerPhase::Cancel | PointerPhase::Leave);
        if self.drag.is_released() || !(terminal || self.contact == event.source) { return Update::ignored(); }
        match event.phase {
            PointerPhase::Down => Update::consumed(),
            PointerPhase::Move => {
                self.drag.move_to(event.pos);
                Update::intent(ReorderStep::Moved(event.pos)).with_rebuild()
            }
            PointerPhase::Up => {
                self.drag.release(event.pos, seq());
                Update::intent(ReorderStep::Dropped(event.pos)).with_release().with_rebuild()
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.drag.release(self.drag.origin, 0);
                Update::intent(ReorderStep::Cancelled).with_release().with_rebuild()
            }
        }
    }

    pub fn edge_scroll(&mut self, viewport: Rect, now_ns: u64) -> f32 {
        let elapsed = now_ns.saturating_sub(std::mem::replace(&mut self.moved_ns, now_ns)).min(EDGE_SCROLL_MAX_STEP_NS);
        let [x, y] = self.drag.current;
        if self.drag.is_released() || x < viewport.x || x > viewport.max_x() { return 0.0; }
        let direction = if (viewport.y - EDGE_SCROLL_OUTSIDE..viewport.y + EDGE_SCROLL_BAND).contains(&y) { -1.0 }
            else if (viewport.max_y() - EDGE_SCROLL_BAND..=viewport.max_y() + EDGE_SCROLL_OUTSIDE).contains(&y) { 1.0 }
            else { 0.0 };
        direction * EDGE_SCROLL_SPEED * elapsed as f32 * 1e-9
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

pub struct DropIndicator { pub rect: Rect }

impl DropIndicator {
    pub fn paint<T, O, Th: ReorderCatalog>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.reorder_style(ctx.tone);
        if self.rect.width <= INDICATOR_LINE_MAX_THICKNESS || self.rect.height <= INDICATOR_LINE_MAX_THICKNESS {
            ctx.declare(self.rect).radii(Radii::ZERO).fill(style.indicator).finish();
        } else {
            ctx.declare(self.rect).shape(style.shape).radius(style.indicator_radius).fill(style.indicator_fill)
                .border(Border::new(style.indicator, style.indicator_border)).finish();
        }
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
}
