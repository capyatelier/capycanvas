use std::cell::Cell;
use ctk_scene::{Rect, TransformId};

use crate::motion::ScrollFlingAnim;
use crate::mount::MountId;
use crate::pointer::{LONG_PRESS_NS, LONG_PRESS_SLOP, allows_drag_scroll, allows_long_press};
use crate::text_edit::KeyModifiers;
use crate::update::{PressGrant, Update};
use crate::widget::scrollbar::ScrollAreaKey;

pub const DEFAULT_DRAG_SLOP: f32 = 6.0;
pub const DEFAULT_DOUBLE_CLICK_NS: u64 = 350_000_000;
pub const DEFAULT_DOUBLE_CLICK_DIST: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Primary,
    Secondary,
    Middle,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerSource {
    Mouse { button: MouseButton },
    Touch { id: u64 },
    Pen { tool_id: u64 },
}

impl PointerSource {
    pub(crate) fn matches_continuation(self, other: Self) -> bool {
        match (self, other) {
            (Self::Mouse { button: a }, Self::Mouse { button: b }) => a == b,
            (Self::Touch { id: a }, Self::Touch { id: b }) => a == b,
            (Self::Pen { tool_id: a }, Self::Pen { tool_id: b }) => a == b,
            _ => false,
        }
    }

    pub const fn is_touch(self) -> bool {
        matches!(self, Self::Touch { .. })
    }

    pub const fn is_pen(self) -> bool {
        matches!(self, Self::Pen { .. })
    }

    pub const fn pen_tool_id(self) -> Option<u64> {
        match self {
            Self::Pen { tool_id } => Some(tool_id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
    Leave,
}

pub struct PointerEvent {
    pub source: PointerSource,
    pub phase: PointerPhase,
    pub pos: [f32; 2],
    pub viewport: [f32; 2],
    pub modifiers: KeyModifiers,
    press_grant: Cell<Option<PressGrant>>,
    pub now_ns: u64,
}

impl std::fmt::Debug for PointerEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PointerEvent")
            .field("source", &self.source)
            .field("phase", &self.phase)
            .field("pos", &self.pos)
            .field("viewport", &self.viewport)
            .field("modifiers", &self.modifiers)
            .field("now_ns", &self.now_ns)
            .finish()
    }
}

impl PointerEvent {
    pub const fn from_source(
        source: PointerSource,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> Self {
        Self {
            source,
            phase,
            pos,
            viewport,
            modifiers: KeyModifiers { ctrl: false, shift: false, alt: false, logo: false },
            press_grant: Cell::new(None),
            now_ns,
        }
    }

    pub const fn mouse(
        button: MouseButton,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> Self {
        Self::from_source(PointerSource::Mouse { button }, phase, pos, viewport, now_ns)
    }

    pub const fn touch(
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> Self {
        Self::from_source(PointerSource::Touch { id }, phase, pos, viewport, now_ns)
    }

    pub const fn pen(
        tool_id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> Self {
        Self::from_source(PointerSource::Pen { tool_id }, phase, pos, viewport, now_ns)
    }

    pub const fn cancel(pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Self {
        Self::mouse(MouseButton::Primary, PointerPhase::Cancel, pos, viewport, now_ns)
    }

    pub const fn leave(viewport: [f32; 2], now_ns: u64) -> Self {
        Self::mouse(MouseButton::Primary, PointerPhase::Leave, [0.0, 0.0], viewport, now_ns)
    }

    pub const fn with_modifiers(mut self, modifiers: KeyModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    pub fn with_press_grant(self, grant: Option<PressGrant>) -> Self {
        self.press_grant.set(grant);
        self
    }

    pub fn take_press_grant(&self) -> Option<PressGrant> {
        self.press_grant.take()
    }

    pub fn with_phase(&self, phase: PointerPhase) -> Self {
        Self {
            source: self.source,
            phase,
            pos: self.pos,
            viewport: self.viewport,
            modifiers: self.modifiers,
            press_grant: Cell::new(None),
            now_ns: self.now_ns,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ClickRecord<T> {
    target: T,
    pos: [f32; 2],
    time_ns: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct DoubleClickTracker<T = ()> {
    last: Option<ClickRecord<T>>,
    max_interval_ns: u64,
    max_distance: f32,
}

impl<T> Default for DoubleClickTracker<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> DoubleClickTracker<T> {
    pub const fn new() -> Self {
        Self {
            last: None,
            max_interval_ns: DEFAULT_DOUBLE_CLICK_NS,
            max_distance: DEFAULT_DOUBLE_CLICK_DIST,
        }
    }

    pub fn clear(&mut self) {
        self.last = None;
    }

    pub fn record(&mut self, target: T, pos: [f32; 2], now_ns: u64) -> bool
    where
        T: PartialEq,
    {
        let is_double = self.last.as_ref().is_some_and(|prev| {
            prev.target == target
                && now_ns.saturating_sub(prev.time_ns) <= self.max_interval_ns
                && (pos[0] - prev.pos[0]).hypot(pos[1] - prev.pos[1]) <= self.max_distance
        });
        self.last = (!is_double).then_some(ClickRecord { target, pos, time_ns: now_ns });
        is_double
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInput {
    pub pos: [f32; 2],
    pub delta: [f32; 2],
    pub modifiers: KeyModifiers,
    pub now_ns: u64,
}

impl ScrollInput {
    pub const fn new(pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> Self {
        Self {
            pos,
            delta,
            modifiers: KeyModifiers { ctrl: false, shift: false, alt: false, logo: false },
            now_ns,
        }
    }

    pub const fn with_modifiers(mut self, modifiers: KeyModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CaptureAction {
    #[default]
    None,
    Request,
    Scroll,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    OverrideTransform(TransformId, [f32; 2]),
    ClearOverride(TransformId),
    ScrollTo(ScrollAreaKey, f32),
    StartFling(ScrollFlingAnim),
    CancelFling(ScrollAreaKey),
}

#[derive(Clone, Copy, Debug)]
pub struct OptimisticDrag<K> {
    pub kind: K,
    pub transform_id: Option<TransformId>,
    pub origin: [f32; 2],
    pub current: [f32; 2],
    pub release_pending_seq: Option<u64>,
}

impl<K> OptimisticDrag<K> {
    pub fn start(kind: K, transform_id: Option<TransformId>, origin: [f32; 2]) -> Self {
        Self { kind, transform_id, origin, current: origin, release_pending_seq: None }
    }

    pub fn is_released(&self) -> bool {
        self.release_pending_seq.is_some()
    }

    pub fn delta(&self) -> [f32; 2] {
        [self.current[0] - self.origin[0], self.current[1] - self.origin[1]]
    }

    pub fn distance(&self) -> f32 {
        let d = self.delta();
        d[0].hypot(d[1])
    }

    pub fn move_to(&mut self, pos: [f32; 2]) -> [f32; 2] {
        self.current = pos;
        self.delta()
    }

    pub fn release(&mut self, pos: [f32; 2], seq: u64) -> Option<TransformId> {
        self.current = pos;
        self.release_pending_seq = Some(seq);
        self.transform_id
    }

    pub fn reconcile(slot: &mut Option<Self>, acked_seq: u64) -> (bool, Option<TransformId>) {
        if !slot
            .as_ref()
            .and_then(|d| d.release_pending_seq)
            .is_some_and(|seq| acked_seq >= seq)
        {
            return (false, None);
        }
        (true, slot.take().and_then(|d| d.transform_id))
    }

    pub fn direct_gesture(&self, base_offset: [f32; 2]) -> Option<crate::motion::DirectGestureBinding> {
        if self.is_released() {
            return None;
        }
        Some(crate::motion::DirectGestureBinding::translate(
            crate::DirectTransforms::One(self.transform_id?),
            self.origin,
            base_offset,
            [1.0, 1.0],
            1.0e6,
        ))
    }
}

pub fn click_button_pointer<I>(
    phase: PointerPhase,
    hovered: bool,
    on_click: impl FnOnce() -> I,
) -> Update<I> {
    button_pointer_update(phase, hovered, || Update::intent(on_click()))
}

pub fn button_pointer_update<I>(
    phase: PointerPhase, hovered: bool, on_click: impl FnOnce() -> Update<I>,
) -> Update<I> {
    match phase {
        PointerPhase::Down => Update::consumed().with_capture(),
        PointerPhase::Move => Update::consumed(),
        PointerPhase::Up if hovered => {
            let mut update = on_click();
            update.consumed = true;
            update.with_release()
        }
        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureDecision {
    Undecided,
    HorizontalSwipe,
    VerticalScroll,
    Drag,
}

#[derive(Clone, Copy, Debug)]
pub struct GestureArbiter {
    pub origin: [f32; 2],
    last_pos: [f32; 2],
    last_ns: u64,
    pub velocity: [f32; 2],
    pub decision: GestureDecision,
    slop: f32,
}

impl GestureArbiter {
    pub fn new(origin: [f32; 2], now_ns: u64, slop: f32) -> Self {
        Self {
            origin,
            last_pos: origin,
            last_ns: now_ns,
            velocity: [0.0, 0.0],
            decision: GestureDecision::Undecided,
            slop,
        }
    }

    pub fn update_velocity(&mut self, pos: [f32; 2], now_ns: u64) {
        let dt_s = (now_ns.saturating_sub(self.last_ns) as f32 / 1_000_000_000.0).max(0.001);
        let vx = (self.last_pos[0] - pos[0]) / dt_s;
        let vy = (self.last_pos[1] - pos[1]) / dt_s;
        self.velocity[0] = self.velocity[0] * 0.4 + vx * 0.6;
        self.velocity[1] = self.velocity[1] * 0.4 + vy * 0.6;
        self.last_pos = pos;
        self.last_ns = now_ns;
    }

    pub fn arbitrate(
        &mut self,
        pos: [f32; 2],
        source: PointerSource,
        can_swipe_left: bool,
        can_swipe_right: bool,
        can_scroll: bool,
        prefer_drag: bool,
    ) -> GestureDecision {
        if self.decision != GestureDecision::Undecided {
            return self.decision;
        }
        let dx = pos[0] - self.origin[0];
        let dy = pos[1] - self.origin[1];
        if dx.hypot(dy) < self.slop {
            return GestureDecision::Undecided;
        }
        if dx.abs() > dy.abs() * 1.15
            && ((dx < 0.0 && can_swipe_left) || (dx > 0.0 && can_swipe_right))
        {
            self.decision = GestureDecision::HorizontalSwipe;
        } else if can_scroll && !prefer_drag && allows_drag_scroll(source) {
            self.decision = GestureDecision::VerticalScroll;
        } else {
            self.decision = GestureDecision::Drag;
        }
        self.decision
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureTransition {
    #[default]
    Unchanged,
    Started(PointerSource),
    Released(PointerSource),
    Cancelled(PointerSource),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActiveCapture<K> {
    pub(crate) owner: K,
    pub(crate) mount_id: Option<MountId>,
    pub(crate) source: PointerSource,
    pub(crate) contact_gen: u64,
    pub(crate) origin: [f32; 2],
    pub(crate) current: [f32; 2],
    pub(crate) viewport: [f32; 2],
    pub(crate) modifiers: KeyModifiers,
    pub(crate) hit_rect: Rect,
    pub(crate) started_ns: u64,
    pub(crate) moved_past_slop: bool,
    deferred_touch_press: bool,
    pub(crate) long_press_due_ns: Option<u64>,
}

impl<K> ActiveCapture<K> {
    pub(crate) fn cancel_event(&self, now_ns: u64) -> PointerEvent {
        PointerEvent::from_source(
            self.source,
            PointerPhase::Cancel,
            self.current,
            self.viewport,
            now_ns,
        )
        .with_modifiers(self.modifiers)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct InputDispatcher<K> {
    active_capture: Option<ActiveCapture<K>>,
    long_press_consumed: Option<PointerSource>,
    next_contact_gen: u64,
    drag_slop: f32,
}

impl<K> Default for InputDispatcher<K> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DueLongPress<K> {
    pub(crate) owner: K,
    pub(crate) mount_id: Option<MountId>,
    pub(crate) source: PointerSource,
    pub(crate) pos: [f32; 2],
    pub(crate) modifiers: KeyModifiers,
    pub(crate) hit_rect: Rect,
}

impl<K> InputDispatcher<K> {
    pub(crate) fn new() -> Self {
        Self {
            active_capture: None,
            long_press_consumed: None,
            next_contact_gen: 1,
            drag_slop: DEFAULT_DRAG_SLOP,
        }
    }

    pub(crate) fn has_capture(&self) -> bool {
        self.active_capture.is_some()
    }

    pub(crate) fn shows_press(&self) -> bool {
        self.active_capture.as_ref().is_none_or(|c| !c.deferred_touch_press)
    }

    pub fn captured_owner(&self) -> Option<K>
    where
        K: Clone,
    {
        self.active_capture.as_ref().map(|c| c.owner.clone())
    }

    pub(crate) fn captured_mount_id(&self) -> Option<MountId> {
        self.active_capture.as_ref().and_then(|c| c.mount_id)
    }

    pub(crate) fn next_long_press_deadline_ns(&self) -> Option<u64> {
        self.active_capture.as_ref().and_then(|c| c.long_press_due_ns)
    }

    pub(crate) fn cancel_long_press(&mut self) -> bool {
        self.active_capture
            .as_mut()
            .and_then(|c| c.long_press_due_ns.take())
            .is_some()
    }

    pub(crate) fn disarm_due_long_press(&mut self, now_ns: u64) -> Option<DueLongPress<K>>
    where
        K: Clone,
    {
        let cap = self.active_capture.as_mut()?;
        let due = cap.long_press_due_ns?;
        if now_ns < due {
            return None;
        }
        cap.long_press_due_ns = None;
        Some(DueLongPress {
            owner: cap.owner.clone(),
            mount_id: cap.mount_id,
            source: cap.source,
            pos: cap.current,
            modifiers: cap.modifiers,
            hit_rect: cap.hit_rect,
        })
    }

    pub(crate) fn commit_long_press(&mut self) -> Option<ActiveCapture<K>> {
        let cap = self.active_capture.take()?;
        self.long_press_consumed = Some(cap.source);
        Some(cap)
    }

    pub(crate) fn discard_stale_capture(&mut self) -> Option<PointerSource> {
        self.active_capture.take().map(|cap| cap.source)
    }

    pub(crate) fn clear_capture_if(&mut self, mut pred: impl FnMut(&K) -> bool) -> bool {
        if self.active_capture.as_ref().is_some_and(|c| pred(&c.owner)) {
            self.active_capture = None;
            return true;
        }
        false
    }

    fn alloc_contact_gen(&mut self) -> u64 {
        let generation = self.next_contact_gen;
        self.next_contact_gen = self.next_contact_gen.wrapping_add(1).max(1);
        generation
    }

    pub(crate) fn cancel_active<I>(
        &mut self,
        now_ns: u64,
        cancel_fn: impl FnOnce(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        let Some(cap) = self.active_capture.take() else {
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        let ev = cap.cancel_event(now_ns);
        (cancel_fn(cap.owner, &ev), CaptureTransition::Cancelled(cap.source))
    }

    #[cfg(test)]
    pub(crate) fn on_popup_opened<I>(
        &mut self,
        now_ns: u64,
        cancel_fn: impl FnOnce(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        self.cancel_active(now_ns, cancel_fn)
    }

    pub(crate) fn dispatch_pointer<I, FHit, FRoute>(
        &mut self,
        event: PointerEvent,
        hit_fn: FHit,
        mut route_fn: FRoute,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
        FHit: FnOnce([f32; 2]) -> Option<(K, Option<MountId>, Rect)>,
        FRoute: FnMut(K, &PointerEvent) -> Update<I>,
    {
        if let Some(consumed_src) = self.long_press_consumed
            && consumed_src.matches_continuation(event.source)
        {
            match event.phase {
                PointerPhase::Move => return (Update::consumed(), CaptureTransition::Unchanged),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                    self.long_press_consumed = None;
                    return (Update::consumed(), CaptureTransition::Unchanged);
                }
                PointerPhase::Down => {
                    self.long_press_consumed = None;
                }
            }
        }
        match event.phase {
            PointerPhase::Down => {
                if matches!(
                    event.source,
                    PointerSource::Mouse { button }
                        if !matches!(button, MouseButton::Primary | MouseButton::Middle)
                ) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                if event.source.is_touch() && self.active_capture.is_some() {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let mut combined = Update::ignored();
                let mut cancelled_stale = None;
                if let Some(stale) = self.active_capture.take() {
                    let cancel_ev = stale.cancel_event(event.now_ns);
                    cancelled_stale = Some(stale.source);
                    combined.merge(route_fn(stale.owner, &cancel_ev));
                }
                let Some((owner, mount_id, hit_rect)) = hit_fn(event.pos) else {
                    let transition = cancelled_stale
                        .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled);
                    return (combined, transition);
                };
                let resp = route_fn(owner.clone(), &event);
                let transition = if resp.requests_capture() {
                    let contact_gen = self.alloc_contact_gen();
                    let long_press_due_ns = (resp.long_press && allows_long_press(event.source))
                        .then(|| event.now_ns.saturating_add(LONG_PRESS_NS));
                    self.active_capture = Some(ActiveCapture {
                        owner,
                        mount_id,
                        source: event.source,
                        contact_gen,
                        origin: event.pos,
                        current: event.pos,
                        viewport: event.viewport,
                        modifiers: event.modifiers,
                        hit_rect,
                        started_ns: event.now_ns,
                        moved_past_slop: false,
                        deferred_touch_press: event.source.is_touch() && resp.capture == CaptureAction::Scroll,
                        long_press_due_ns,
                    });
                    CaptureTransition::Started(event.source)
                } else {
                    cancelled_stale
                        .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled)
                };
                combined.merge(resp);
                (combined, transition)
            }
            PointerPhase::Move => {
                let Some(cap) = self.active_capture.as_mut() else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                if !cap.source.matches_continuation(event.source) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                cap.current = event.pos;
                cap.viewport = event.viewport;
                cap.modifiers = event.modifiers;
                let dist = (event.pos[0] - cap.origin[0]).hypot(event.pos[1] - cap.origin[1]);
                if dist >= self.drag_slop {
                    cap.moved_past_slop = true;
                }
                if dist >= LONG_PRESS_SLOP {
                    cap.long_press_due_ns = None;
                }
                let owner = cap.owner.clone();
                let resp = route_fn(owner, &event);
                if resp.capture == CaptureAction::Release {
                    let src = self.active_capture.take().unwrap().source;
                    return (resp, CaptureTransition::Released(src));
                }
                (resp, CaptureTransition::Unchanged)
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                let Some(cap) = self.active_capture.as_ref() else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                if !cap.source.matches_continuation(event.source) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let cap = self.active_capture.take().unwrap();
                let resp = route_fn(cap.owner, &event);
                let transition = if event.phase == PointerPhase::Up {
                    CaptureTransition::Released(cap.source)
                } else {
                    CaptureTransition::Cancelled(cap.source)
                };
                (resp, transition)
            }
            PointerPhase::Leave => {
                if self
                    .active_capture
                    .as_ref()
                    .is_none_or(|cap| !cap.source.matches_continuation(event.source))
                {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let cap = self.active_capture.take().unwrap();
                let leave_ev = PointerEvent::from_source(
                    cap.source,
                    PointerPhase::Leave,
                    event.pos,
                    event.viewport,
                    event.now_ns,
                )
                .with_modifiers(event.modifiers);
                (route_fn(cap.owner, &leave_ev), CaptureTransition::Cancelled(cap.source))
            }
        }
    }
}
