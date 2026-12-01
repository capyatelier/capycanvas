use ctk_scene::TransformId;

use crate::motion::ScrollFlingAnim;
use crate::sliders::ScrollKey;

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
    pub fn matches_continuation(self, other: Self) -> bool {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInput {
    pub pos: [f32; 2],
    pub delta: [f32; 2],
    pub now_ns: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureAction {
    #[default]
    None,
    Request,
    Keep,
    Release,
}

#[derive(Clone, Debug)]
pub struct EventResponse<Msg> {
    pub messages: Vec<Msg>,
    pub consumed: bool,
    pub needs_rebuild: bool,
    pub capture: CaptureAction,
    pub compositor_override: Option<(TransformId, [f32; 2])>,
    pub clear_compositor_override: Option<TransformId>,
    pub scroll_update: Option<(ScrollKey, f32)>,
    pub start_scroll_fling: Option<ScrollFlingAnim>,
    pub cancel_scroll_fling: Option<ScrollKey>,
    pub start_window_move: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
}

impl<Msg> Default for EventResponse<Msg> {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            consumed: false,
            needs_rebuild: false,
            capture: CaptureAction::None,
            compositor_override: None,
            clear_compositor_override: None,
            scroll_update: None,
            start_scroll_fling: None,
            cancel_scroll_fling: None,
            start_window_move: false,
            glass_changed: false,
            popup_changed: false,
            ime_changed: false,
            a11y_changed: false,
        }
    }
}

impl<Msg> EventResponse<Msg> {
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

    pub fn with_override(mut self, tx: TransformId, offset: [f32; 2]) -> Self {
        self.compositor_override = Some((tx, offset));
        self
    }

    pub fn with_clear_override(mut self, tx: TransformId) -> Self {
        self.clear_compositor_override = Some(tx);
        self
    }

    pub fn with_clear_override_opt(mut self, tx: Option<TransformId>) -> Self {
        self.clear_compositor_override = tx;
        self
    }

    pub fn with_glass_changed(mut self) -> Self {
        self.glass_changed = true;
        self
    }

    pub fn with_ime_a11y(mut self) -> Self {
        self.ime_changed = true;
        self.a11y_changed = true;
        self
    }

    pub fn merge(&mut self, other: Self) {
        self.messages.extend(other.messages);
        self.consumed |= other.consumed;
        self.needs_rebuild |= other.needs_rebuild;
        if other.capture != CaptureAction::None {
            self.capture = other.capture;
        }
        if other.compositor_override.is_some() {
            self.compositor_override = other.compositor_override;
        }
        if other.clear_compositor_override.is_some() {
            self.clear_compositor_override = other.clear_compositor_override;
        }
        if other.scroll_update.is_some() {
            self.scroll_update = other.scroll_update;
        }
        if other.start_scroll_fling.is_some() {
            self.start_scroll_fling = other.start_scroll_fling;
        }
        if other.cancel_scroll_fling.is_some() {
            self.cancel_scroll_fling = other.cancel_scroll_fling;
        }
        self.start_window_move |= other.start_window_move;
        self.glass_changed |= other.glass_changed;
        self.popup_changed |= other.popup_changed;
        self.ime_changed |= other.ime_changed;
        self.a11y_changed |= other.a11y_changed;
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
    pub last_pos: [f32; 2],
    pub last_ns: u64,
    pub velocity: [f32; 2],
    pub decision: GestureDecision,
    pub slop: f32,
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
pub struct ActiveCapture<K> {
    pub owner: K,
    pub source: PointerSource,
    pub contact_gen: u64,
    pub origin: [f32; 2],
    pub current: [f32; 2],
    pub started_ns: u64,
    pub moved_past_slop: bool,
}

#[derive(Clone, Copy, Debug)]
struct ClickRecord {
    tag: u64,
    time_ns: u64,
    pos: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct InputDispatcher<K> {
    active_capture: Option<ActiveCapture<K>>,
    next_contact_gen: u64,
    last_click: Option<ClickRecord>,
    pub drag_slop: f32,
    pub double_click_ns: u64,
    pub double_click_dist: f32,
}

impl<K> Default for InputDispatcher<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> InputDispatcher<K> {
    pub fn new() -> Self {
        Self {
            active_capture: None,
            next_contact_gen: 1,
            last_click: None,
            drag_slop: DEFAULT_DRAG_SLOP,
            double_click_ns: DEFAULT_DOUBLE_CLICK_NS,
            double_click_dist: DEFAULT_DOUBLE_CLICK_DIST,
        }
    }

    pub fn has_capture(&self) -> bool {
        self.active_capture.is_some()
    }

    pub fn active_capture(&self) -> Option<&ActiveCapture<K>> {
        self.active_capture.as_ref()
    }

    pub fn captured_owner(&self) -> Option<K>
    where
        K: Copy,
    {
        self.active_capture.as_ref().map(|c| c.owner)
    }

    pub fn captured_source(&self) -> Option<PointerSource> {
        self.active_capture.as_ref().map(|c| c.source)
    }

    pub fn alloc_contact_gen(&mut self) -> u64 {
        let generation = self.next_contact_gen;
        self.next_contact_gen = self.next_contact_gen.wrapping_add(1).max(1);
        generation
    }

    pub fn check_and_record_double_click(&mut self, tag: u64, pos: [f32; 2], now_ns: u64) -> bool {
        let is_double = self.last_click.is_some_and(|prev| {
            prev.tag == tag
                && now_ns.saturating_sub(prev.time_ns) <= self.double_click_ns
                && (pos[0] - prev.pos[0]).hypot(pos[1] - prev.pos[1]) <= self.double_click_dist
        });
        if is_double {
            self.last_click = None;
        } else {
            self.last_click = Some(ClickRecord {
                tag,
                time_ns: now_ns,
                pos,
            });
        }
        is_double
    }

    pub fn cancel_active<Msg>(
        &mut self,
        cancel_fn: impl FnOnce(K) -> EventResponse<Msg>,
    ) -> EventResponse<Msg>
    where
        K: Copy,
    {
        let Some(cap) = self.active_capture.take() else {
            return EventResponse::default();
        };
        cancel_fn(cap.owner)
    }

    pub fn on_popup_opened<Msg>(
        &mut self,
        cancel_fn: impl FnOnce(K) -> EventResponse<Msg>,
    ) -> EventResponse<Msg>
    where
        K: Copy,
    {
        self.cancel_active(cancel_fn)
    }

    pub fn on_pointer_leave<Msg>(
        &mut self,
        cancel_fn: impl FnOnce(K) -> EventResponse<Msg>,
    ) -> EventResponse<Msg>
    where
        K: Copy,
    {
        self.cancel_active(cancel_fn)
    }

    pub fn dispatch_pointer<Msg, FHit, FRoute>(
        &mut self,
        event: PointerEvent,
        hit_fn: FHit,
        mut route_fn: FRoute,
    ) -> EventResponse<Msg>
    where
        K: Copy,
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
                let resp = route_fn(owner, &event);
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
                let owner = cap.owner;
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
