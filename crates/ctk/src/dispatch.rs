use accesskit::NodeId;
use ctk_scene::TransformId;

use crate::motion::ScrollFlingAnim;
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
    Pen,
}

impl PointerSource {
    fn matches_continuation(self, other: Self) -> bool {
        match (self, other) {
            (Self::Mouse { .. }, Self::Mouse { .. }) => true,
            (Self::Touch { id: a }, Self::Touch { id: b }) => a == b,
            (Self::Pen, Self::Pen) => true,
            _ => false,
        }
    }

    pub fn is_touch(self) -> bool {
        matches!(self, Self::Touch { .. })
    }

    pub fn is_pen(self) -> bool {
        matches!(self, Self::Pen)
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub source: PointerSource,
    pub phase: PointerPhase,
    pub pos: [f32; 2],
    pub viewport: [f32; 2],
    pub now_ns: u64,
}

impl PointerEvent {
    pub const fn mouse(button: MouseButton, phase: PointerPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Self {
        Self { source: PointerSource::Mouse { button }, phase, pos, viewport, now_ns }
    }

    pub const fn touch(id: u64, phase: PointerPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Self {
        Self { source: PointerSource::Touch { id }, phase, pos, viewport, now_ns }
    }

    pub const fn pen(phase: PointerPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Self {
        Self { source: PointerSource::Pen, phase, pos, viewport, now_ns }
    }

    pub const fn cancel(pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> Self {
        Self { source: PointerSource::Mouse { button: MouseButton::Primary }, phase: PointerPhase::Cancel, pos, viewport, now_ns }
    }

    pub const fn leave(viewport: [f32; 2], now_ns: u64) -> Self {
        Self { source: PointerSource::Mouse { button: MouseButton::Primary }, phase: PointerPhase::Leave, pos: [0.0, 0.0], viewport, now_ns }
    }
}

#[derive(Clone, Copy, Debug)]
struct ClickRecord<T> { target: T, pos: [f32; 2], time_ns: u64 }

#[derive(Clone, Copy, Debug)]
pub struct DoubleClickTracker<T = ()> {
    last: Option<ClickRecord<T>>,
    max_interval_ns: u64,
    max_distance: f32,
}

impl<T> Default for DoubleClickTracker<T> {
    fn default() -> Self { Self::new() }
}

impl<T> DoubleClickTracker<T> {
    pub const fn new() -> Self { Self { last: None, max_interval_ns: DEFAULT_DOUBLE_CLICK_NS, max_distance: DEFAULT_DOUBLE_CLICK_DIST } }
    pub fn clear(&mut self) { self.last = None; }

    pub fn record(&mut self, target: T, pos: [f32; 2], now_ns: u64) -> bool where T: PartialEq {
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
    pub now_ns: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CaptureAction {
    #[default]
    None,
    Request,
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

#[derive(Clone, Debug)]
pub struct EventResponse<Msg> {
    pub messages: Vec<Msg>,
    pub consumed: bool,
    pub needs_rebuild: bool,
    pub(crate) capture: CaptureAction,
    pub effects: Vec<Effect>,
    pub start_window_move: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub focus: Option<NodeId>,
}

impl<Msg> Default for EventResponse<Msg> {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            consumed: false,
            needs_rebuild: false,
            capture: CaptureAction::None,
            effects: Vec::new(),
            start_window_move: false,
            glass_changed: false,
            popup_changed: false,
            ime_changed: false,
            a11y_changed: false,
            focus: None,
        }
    }
}

impl<Msg> EventResponse<Msg> {
    pub fn ignored() -> Self {
        Self::default()
    }

    pub fn consumed() -> Self {
        Self {
            consumed: true,
            ..Default::default()
        }
    }

    pub fn action(msg: Msg) -> Self {
        Self {
            messages: vec![msg],
            consumed: true,
            needs_rebuild: true,
            ..Default::default()
        }
    }

    pub fn with_msg(mut self, msg: Msg) -> Self {
        self.messages.push(msg);
        self
    }

    pub fn with_rebuild(mut self) -> Self {
        self.needs_rebuild = true;
        self
    }

    pub fn with_capture(mut self) -> Self {
        self.capture = CaptureAction::Request;
        self
    }

    pub fn with_release(mut self) -> Self {
        self.capture = CaptureAction::Release;
        self
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effects.push(effect);
        self
    }

    pub fn with_clear_override_opt(mut self, tx: Option<TransformId>) -> Self {
        self.effects.extend(tx.map(Effect::ClearOverride));
        self
    }

    pub fn with_glass_changed(mut self) -> Self {
        self.glass_changed = true;
        self
    }

    pub fn with_popup_changed(mut self) -> Self {
        self.popup_changed = true;
        self
    }

    pub fn with_a11y(mut self) -> Self {
        self.a11y_changed = true;
        self
    }

    pub fn with_ime_a11y(mut self) -> Self {
        self.ime_changed = true;
        self.a11y_changed = true;
        self
    }

    pub fn with_focus(mut self, node: NodeId) -> Self {
        self.focus = Some(node);
        self
    }

    pub fn merge(&mut self, other: Self) {
        self.messages.extend(other.messages);
        self.consumed |= other.consumed;
        self.needs_rebuild |= other.needs_rebuild;
        if other.capture != CaptureAction::None {
            self.capture = other.capture;
        }
        self.effects.extend(other.effects);
        self.start_window_move |= other.start_window_move;
        self.glass_changed |= other.glass_changed;
        self.popup_changed |= other.popup_changed;
        self.ime_changed |= other.ime_changed;
        self.a11y_changed |= other.a11y_changed;
        if other.focus.is_some() {
            self.focus = other.focus;
        }
    }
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

    pub fn is_released(&self) -> bool { self.release_pending_seq.is_some() }

    pub fn delta(&self) -> [f32; 2] { [self.current[0] - self.origin[0], self.current[1] - self.origin[1]] }

    pub fn distance(&self) -> f32 { let d = self.delta(); d[0].hypot(d[1]) }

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
        if !slot.as_ref().and_then(|d| d.release_pending_seq).is_some_and(|seq| acked_seq >= seq) {
            return (false, None);
        }
        (true, slot.take().and_then(|d| d.transform_id))
    }

    pub fn direct_gesture(&self, base_offset: [f32; 2]) -> Option<crate::motion::DirectGestureBinding> {
        if self.is_released() { return None; }
        Some(crate::motion::DirectGestureBinding::translate(vec![self.transform_id?], self.origin, base_offset, [1.0, 1.0], 1.0e6))
    }
}

pub fn click_button_pointer<Msg>(
    phase: PointerPhase,
    hovered: bool,
    on_click: impl FnOnce() -> Msg,
) -> EventResponse<Msg> {
    match phase {
        PointerPhase::Down => EventResponse::consumed().with_capture(),
        PointerPhase::Move => EventResponse::consumed(),
        PointerPhase::Up => {
            let mut r = EventResponse::consumed().with_release();
            if hovered { r.messages.push(on_click()); }
            r
        }
        PointerPhase::Cancel | PointerPhase::Leave => EventResponse::consumed().with_release(),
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
        } else if can_scroll && !prefer_drag && !source.is_pen() {
            self.decision = GestureDecision::VerticalScroll;
        } else {
            self.decision = GestureDecision::Drag;
        }
        self.decision
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveCapture<K> {
    owner: K,
    source: PointerSource,
    contact_gen: u64,
    origin: [f32; 2],
    current: [f32; 2],
    started_ns: u64,
    moved_past_slop: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct InputDispatcher<K> {
    active_capture: Option<ActiveCapture<K>>,
    next_contact_gen: u64,
    drag_slop: f32,
}

impl<K> Default for InputDispatcher<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> InputDispatcher<K> {
    pub(crate) fn new() -> Self {
        Self {
            active_capture: None,
            next_contact_gen: 1,
            drag_slop: DEFAULT_DRAG_SLOP,
        }
    }

    pub(crate) fn has_capture(&self) -> bool {
        self.active_capture.is_some()
    }

    pub fn captured_owner(&self) -> Option<K>
    where
        K: Clone,
    {
        self.active_capture.as_ref().map(|c| c.owner.clone())
    }

    fn alloc_contact_gen(&mut self) -> u64 {
        let generation = self.next_contact_gen;
        self.next_contact_gen = self.next_contact_gen.wrapping_add(1).max(1);
        generation
    }

    pub(crate) fn cancel_active<Msg>(
        &mut self,
        cancel_fn: impl FnOnce(K) -> EventResponse<Msg>,
    ) -> EventResponse<Msg>
    where
        K: Clone,
    {
        let Some(cap) = self.active_capture.take() else {
            return EventResponse::default();
        };
        cancel_fn(cap.owner)
    }

    #[cfg(test)]
    pub(crate) fn on_popup_opened<Msg>(
        &mut self,
        cancel_fn: impl FnOnce(K) -> EventResponse<Msg>,
    ) -> EventResponse<Msg>
    where
        K: Clone,
    {
        self.cancel_active(cancel_fn)
    }

    pub(crate) fn dispatch_pointer<Msg, FHit, FRoute>(
        &mut self,
        event: PointerEvent,
        hit_fn: FHit,
        mut route_fn: FRoute,
    ) -> EventResponse<Msg>
    where
        K: Clone,
        FHit: FnOnce([f32; 2]) -> Option<K>,
        FRoute: FnMut(K, &PointerEvent) -> EventResponse<Msg>,
    {
        match event.phase {
            PointerPhase::Down => {
                if matches!(
                    event.source,
                    PointerSource::Mouse { button } if button != MouseButton::Primary
                ) {
                    return EventResponse::default();
                }
                if event.source.is_touch() && self.active_capture.is_some() {
                    return EventResponse::default();
                }
                let mut combined = EventResponse::default();
                if let Some(stale) = self.active_capture.take() {
                    let cancel_ev = PointerEvent {
                        phase: PointerPhase::Cancel,
                        ..event
                    };
                    combined.merge(route_fn(stale.owner, &cancel_ev));
                }
                let Some(owner) = hit_fn(event.pos) else {
                    return combined;
                };
                let resp = route_fn(owner.clone(), &event);
                if resp.capture == CaptureAction::Request && !resp.popup_changed {
                    let contact_gen = self.alloc_contact_gen();
                    self.active_capture = Some(ActiveCapture {
                        owner,
                        source: event.source,
                        contact_gen,
                        origin: event.pos,
                        current: event.pos,
                        started_ns: event.now_ns,
                        moved_past_slop: false,
                    });
                }
                combined.merge(resp);
                combined
            }
            PointerPhase::Move => {
                let Some(cap) = self.active_capture.as_mut() else {
                    return EventResponse::default();
                };
                if !cap.source.matches_continuation(event.source) {
                    return EventResponse::default();
                }
                cap.current = event.pos;
                if (event.pos[0] - cap.origin[0]).hypot(event.pos[1] - cap.origin[1])
                    >= self.drag_slop
                {
                    cap.moved_past_slop = true;
                }
                let owner = cap.owner.clone();
                let resp = route_fn(owner, &event);
                if resp.capture == CaptureAction::Release {
                    self.active_capture = None;
                }
                resp
            }
            PointerPhase::Up => {
                let Some(cap) = self.active_capture.as_ref() else {
                    return EventResponse::default();
                };
                if !cap.source.matches_continuation(event.source) {
                    return EventResponse::default();
                }
                let owner = self.active_capture.take().unwrap().owner;
                route_fn(owner, &event)
            }
            PointerPhase::Cancel => {
                let Some(cap) = self.active_capture.as_ref() else {
                    return EventResponse::default();
                };
                if !cap.source.matches_continuation(event.source) {
                    return EventResponse::default();
                }
                let owner = self.active_capture.take().unwrap().owner;
                route_fn(owner, &event)
            }
            PointerPhase::Leave => {
                let Some(cap) = self.active_capture.take() else {
                    return EventResponse::default();
                };
                route_fn(cap.owner, &event)
            }
        }
    }
}
