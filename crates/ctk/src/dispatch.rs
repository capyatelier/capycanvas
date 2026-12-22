use std::cell::Cell;

use ctk_scene::CursorIcon;

use crate::motion::ScrollFlingAnim;
use crate::text_edit::KeyModifiers;
use crate::update::{PressGrant, Update};
use crate::widget::scrollbar::ScrollAreaKey;

pub const DEFAULT_DOUBLE_CLICK_NS: u64 = contact_gestures::DEFAULT_DOUBLE_CLICK_NS;
pub const TOUCH_DOUBLE_TAP_NS: u64 = contact_gestures::TOUCH_DOUBLE_TAP_NS;
pub const DEFAULT_DOUBLE_CLICK_DIST: f32 = 8.0;
pub const CONTROL_DOUBLE_TAP_DIST: f32 = 100.0;
pub const LARGE_CONTROL_DOUBLE_TAP_DIST: f32 = 150.0;
pub const LARGE_WINDOW_SHORT_SIDE: f32 = 720.0;
pub const LARGE_WINDOW_LONG_SIDE: f32 = 960.0;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContactDevice { Mouse, Pen, Touch }

impl PointerSource {
    pub const fn contact_device(self) -> Option<ContactDevice> {
        match self {
            Self::Mouse { button: MouseButton::Primary } => Some(ContactDevice::Mouse),
            Self::Mouse { .. } => None,
            Self::Pen { .. } => Some(ContactDevice::Pen),
            Self::Touch { .. } => Some(ContactDevice::Touch),
        }
    }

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

    pub const fn is_primary(self) -> bool {
        !matches!(self, Self::Mouse { button } if !matches!(button, MouseButton::Primary))
    }

    pub const fn is_secondary(self) -> bool {
        matches!(self, Self::Mouse { button: MouseButton::Secondary })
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
    pub device_ns: u64,
    pub gesture: Option<contact_gestures::Intent>,
    pub now_ns: u64,
    pub policy: contact_gestures::Policy,
    pub double_click: DoubleClickPolicy,
    window_leave: bool,
    activation: Option<Activation>,
    container: Option<ContainerDrag>,
    click_count: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivateOn { #[default] Release, Press }

/// ```compile_fail,E0423
/// let forged = ctk::Activation(());
/// ```
/// ```compile_fail,E0061
/// let update: ctk::Update<()> = ctk::button_pointer_update(ctk::PointerPhase::Down, true, ctk::Update::ignored);
/// ```
/// ```
/// let up = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, [4.0; 2], [10.0; 2], 0);
/// let update = ctk::button_pointer_update(&up, || ctk::Update::intent(()));
/// assert!(up.activation().is_none() && update.ops.is_empty());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activation(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerHandle { Grip, Title, Tab }

/// ```compile_fail,E0599
/// let body = ctk::ContainerHandle::Body;
/// ```
/// ```compile_fail,E0423
/// let forged = ctk::ContainerDrag(ctk::ContainerHandle::Grip);
/// ```
/// ```
/// let down = ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, [4.0; 2], [10.0; 2], 0);
/// assert!(down.container_drag().is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerDrag(ContainerHandle);

impl ContainerDrag {
    pub const fn handle(self) -> ContainerHandle { self.0 }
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
            modifiers: KeyModifiers { ctrl: false, shift: false, alt: false, logo: false, primary_modifier: crate::text_edit::PrimaryModifier::Control },
            press_grant: Cell::new(None),
            device_ns: now_ns, gesture: None,
            now_ns, policy: contact_gestures::Policy::logical(1.),
            double_click: DoubleClickPolicy { interval_ns: DEFAULT_DOUBLE_CLICK_NS, distance: DEFAULT_DOUBLE_CLICK_DIST },
            window_leave: false, activation: None, container: None, click_count: 0,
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
        Self::mouse(MouseButton::Primary, PointerPhase::Leave, [0.0, 0.0], viewport, now_ns).with_window_leave(true)
    }

    pub fn drag_axis(&self, origin: [f32; 2]) -> Option<contact_gestures::Axis> {
        match (self.gesture, self.source) {
            (Some(contact_gestures::Intent::Drag(axis)), _) => Some(axis),
            (None, PointerSource::Mouse { .. }) => contact_gestures::Axis::motion(origin, self.pos, self.policy.slop),
            _ => None,
        }
    }

    pub const fn slop(&self) -> f32 { self.policy.slop }

    pub fn moved_past(&self, origin: [f32; 2]) -> bool { contact_gestures::Axis::motion(origin, self.pos, self.policy.slop).is_some() }

    pub const fn with_slop(mut self, slop: f32) -> Self { self.policy.slop = slop; self }

    pub const fn with_policy(mut self, policy: contact_gestures::Policy) -> Self { self.policy = policy; self }

    pub const fn with_device_ns(mut self, device_ns: u64) -> Self { self.device_ns = device_ns; self }

    pub const fn with_window_leave(mut self, window_leave: bool) -> Self { self.window_leave = window_leave; self }

    pub const fn with_double_click(mut self, policy: DoubleClickPolicy) -> Self {
        self.double_click = policy;
        self
    }

    pub const fn is_window_leave(&self) -> bool { self.window_leave || matches!(self.phase, PointerPhase::Leave) }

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

    pub const fn activation(&self) -> Option<Activation> { self.activation }

    pub const fn container_drag(&self) -> Option<ContainerDrag> { self.container }

    pub const fn click_count(&self) -> u8 { self.click_count }

    pub const fn is_double_click(&self) -> bool { self.click_count >= 2 }

    pub(crate) fn delivered(&self, activated: bool, container: Option<ContainerHandle>, click_count: u8) -> Self {
        Self {
            press_grant: Cell::new(self.press_grant.take()),
            activation: activated.then_some(Activation(())),
            container: container.map(ContainerDrag),
            click_count,
            ..self.with_phase(self.phase)
        }
    }

    pub(crate) fn held_at(&self, now_ns: u64) -> Self {
        Self { now_ns, ..self.with_phase(PointerPhase::Move) }
    }

    pub fn with_phase(&self, phase: PointerPhase) -> Self {
        Self {
            source: self.source,
            phase,
            pos: self.pos,
            viewport: self.viewport,
            modifiers: self.modifiers,
            press_grant: Cell::new(None),
            now_ns: self.now_ns, device_ns: self.device_ns, gesture: self.gesture,
            policy: self.policy, double_click: self.double_click, window_leave: false, activation: None, container: None, click_count: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ClickRecord<T> {
    target: T,
    device: Option<ContactDevice>,
    pos: [f32; 2],
    time_ns: u64,
    count: u32,
}

impl<T: PartialEq> ClickRecord<T> {
    fn matches(&self, target: &T, device: Option<ContactDevice>, pos: [f32; 2], time_ns: u64, policy: DoubleClickPolicy) -> bool {
        let dist = (pos[0] - self.pos[0]).hypot(pos[1] - self.pos[1]);
        self.target == *target
            && self.device == device
            && time_ns >= self.time_ns
            && time_ns - self.time_ns <= policy.interval_ns
            && dist.is_finite()
            && dist < policy.distance
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MultiTap {
    #[default]
    Target,
    Within { finger: f32, precise: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoubleClickPolicy {
    pub interval_ns: u64,
    pub distance: f32,
}

impl Default for DoubleClickPolicy {
    fn default() -> Self {
        Self { interval_ns: DEFAULT_DOUBLE_CLICK_NS, distance: DEFAULT_DOUBLE_CLICK_DIST }
    }
}

impl DoubleClickPolicy {
    pub fn for_source(self, source: PointerSource) -> Self {
        match source {
            PointerSource::Mouse { .. } => self,
            PointerSource::Touch { .. } | PointerSource::Pen { .. } =>
                Self { distance: self.distance.max(DEFAULT_DOUBLE_CLICK_DIST), ..self },
        }
    }

    pub fn control_distance(viewport: [f32; 2]) -> f32 {
        if viewport[0].min(viewport[1]) >= LARGE_WINDOW_SHORT_SIDE
            && viewport[0].max(viewport[1]) >= LARGE_WINDOW_LONG_SIDE
        { LARGE_CONTROL_DOUBLE_TAP_DIST } else { CONTROL_DOUBLE_TAP_DIST }
    }

    pub fn resolve(self, source: PointerSource, viewport: [f32; 2], mode: MultiTap) -> Self {
        let interval_ns = contact_gestures::double_tap_interval_ns(
            matches!(source, PointerSource::Mouse { .. }), Some(self.interval_ns),
        );
        let distance = match mode {
            MultiTap::Target => Self::control_distance(viewport),
            MultiTap::Within { finger, precise } => if source.is_touch() { finger } else { precise },
        };
        Self { interval_ns, distance }
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingTap<T> {
    target: T,
    lane: ContactLane,
    down_pos: [f32; 2],
    moved: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct DoubleClickTracker<T = ()> {
    last: Option<ClickRecord<T>>,
    pending: Option<PendingTap<T>>,
}

impl<T> Default for DoubleClickTracker<T> {
    fn default() -> Self { Self::new() }
}

impl<T> DoubleClickTracker<T> {
    pub const fn new() -> Self { Self { last: None, pending: None } }

    pub fn clear(&mut self) {
        self.last = None;
        self.pending = None;
    }

    pub fn is_pending(&self) -> bool { self.pending.is_some() }

    pub fn has_last(&self) -> bool { self.last.is_some() }

    pub fn last_target(&self) -> Option<&T> { self.last.as_ref().map(|prev| &prev.target) }

    pub fn press(&mut self, target: T, event: &PointerEvent) {
        if event.source.contact_device().is_none() {
            self.clear();
            return;
        }
        self.pending = Some(PendingTap {
            target,
            lane: ContactLane::of(event.source),
            down_pos: event.pos,
            moved: false,
        });
    }

    pub fn step(&mut self, event: &PointerEvent, eligible_up: bool, mode: MultiTap) -> Option<(T, [f32; 2], [f32; 2])>
    where
        T: PartialEq,
    {
        match event.phase {
            PointerPhase::Down => None,
            PointerPhase::Move => {
                if let Some(p) = self.pending.as_mut()
                    && p.lane == ContactLane::of(event.source)
                    && !p.moved
                    && event.moved_past(p.down_pos)
                {
                    p.moved = true;
                    self.last = None;
                }
                None
            }
            PointerPhase::Up => {
                if self.pending.as_ref().is_none_or(|p| p.lane != ContactLane::of(event.source)) {
                    return None;
                }
                let p = self.pending.take()?;
                if !eligible_up || p.moved || event.moved_past(p.down_pos) {
                    self.last = None;
                    return None;
                }
                self.record_tap_origin(p.target, p.down_pos, event, mode)
                    .map(|(target, first)| (target, first, p.down_pos))
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.clear();
                None
            }
        }
    }

    pub fn tap(&mut self, event: &PointerEvent, eligible_up: bool) -> Option<T>
    where
        T: PartialEq,
    {
        self.step(event, eligible_up, MultiTap::Target).map(|(target, _, _)| target)
    }

    fn record_tap_origin(&mut self, target: T, down_pos: [f32; 2], event: &PointerEvent, mode: MultiTap) -> Option<(T, [f32; 2])>
    where
        T: PartialEq,
    {
        let Some(device) = event.source.contact_device() else {
            self.last = None;
            return None;
        };
        if !down_pos[0].is_finite() || !down_pos[1].is_finite()
            || self.last.as_ref().is_some_and(|prev| event.device_ns < prev.time_ns)
        {
            self.last = None;
            return None;
        }
        let policy = event.double_click.resolve(event.source, event.viewport, mode);
        if let Some(prev) = self.last.as_ref().filter(|prev| prev.matches(&target, Some(device), down_pos, event.device_ns, policy)) {
            let first = prev.pos;
            self.last = None;
            return Some((target, first));
        }
        self.last = Some(ClickRecord { target, device: Some(device), pos: down_pos, time_ns: event.device_ns, count: 1 });
        None
    }

    pub fn record_with(&mut self, target: T, pos: [f32; 2], now_ns: u64, policy: DoubleClickPolicy) -> bool
    where
        T: PartialEq,
    {
        if self.last.as_ref().is_some_and(|prev| now_ns < prev.time_ns) {
            self.last = None;
            return false;
        }
        let is_double = self.last.as_ref().is_some_and(|prev| prev.matches(&target, None, pos, now_ns, policy));
        self.last = (!is_double).then_some(ClickRecord { target, device: None, pos, time_ns: now_ns, count: 1 });
        is_double
    }

    pub fn record_tap(&mut self, target: T, down_pos: [f32; 2], event: &PointerEvent, mode: MultiTap) -> bool
    where
        T: PartialEq,
    {
        self.record_tap_origin(target, down_pos, event, mode).is_some()
    }

    pub fn record_count(&mut self, target: T, event: &PointerEvent, mode: MultiTap) -> u32
    where
        T: PartialEq,
    {
        let Some(device) = event.source.contact_device() else {
            self.last = None;
            return 0;
        };
        if !event.pos[0].is_finite() || !event.pos[1].is_finite()
            || self.last.as_ref().is_some_and(|prev| event.device_ns < prev.time_ns)
        {
            self.last = None;
            return 1;
        }
        let policy = event.double_click.resolve(event.source, event.viewport, mode);
        let count = self.last.as_ref()
            .filter(|prev| prev.matches(&target, Some(device), event.pos, event.device_ns, policy))
            .map_or(1, |prev| prev.count.saturating_add(1));
        self.last = Some(ClickRecord { target, device: Some(device), pos: event.pos, time_ns: event.device_ns, count });
        count
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollGesture {
    #[default]
    Detent,
    Held,
    Stream,
    Momentum,
    Lift,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInput {
    pub pos: [f32; 2],
    pub delta: [f32; 2],
    pub modifiers: KeyModifiers,
    pub now_ns: u64,
    pub gesture: ScrollGesture,
    pub input_ns: u64,
}

impl ScrollInput {
    pub const fn new(pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> Self {
        Self {
            pos,
            delta,
            modifiers: KeyModifiers { ctrl: false, shift: false, alt: false, logo: false, primary_modifier: crate::text_edit::PrimaryModifier::Control },
            now_ns,
            gesture: ScrollGesture::Detent,
            input_ns: now_ns,
        }
    }

    pub const fn with_modifiers(mut self, modifiers: KeyModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    pub const fn with_gesture(mut self, gesture: ScrollGesture, input_ns: u64) -> Self {
        self.gesture = gesture;
        self.input_ns = input_ns;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CaptureAction {
    #[default]
    None,
    Request,
    FollowPointerCursor,
    FixedCursor(CursorIcon),
    Scroll,
    Release,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ScrollTo(ScrollAreaKey, f32),
    StartFling(ScrollFlingAnim),
    CancelFling(ScrollAreaKey),
    WriteClipboardText(String),
    ReadClipboardText(accesskit::NodeId),
    WritePrimaryText(String),
    ReadPrimaryText(accesskit::NodeId),
    OpenUri(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingOptimistic<T> {
    value: T,
    ack_floor: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptimisticValue<T> {
    pending: Option<PendingOptimistic<T>>,
}

impl<T> Default for OptimisticValue<T> {
    fn default() -> Self { Self { pending: None } }
}

impl<T> OptimisticValue<T> {
    pub const fn new() -> Self { Self { pending: None } }

    pub fn set(&mut self, value: T, ack_floor: Option<u64>) {
        self.pending = Some(PendingOptimistic { value, ack_floor });
    }

    pub fn arm_ack(&mut self, ack_floor: u64) -> bool {
        let Some(pending) = self.pending.as_mut().filter(|p| p.ack_floor.is_none()) else { return false };
        pending.ack_floor = Some(ack_floor);
        true
    }

    pub fn get(&self) -> Option<&T> {
        self.pending.as_ref().map(|p| &p.value)
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn has_ack_floor(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.ack_floor.is_some())
    }

    pub fn clear(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        if self.pending.as_ref().is_some_and(|p| p.ack_floor.is_some_and(|seq| acked_action_seq >= seq)) {
            self.pending = None;
            true
        } else {
            false
        }
    }

    pub fn resolve<'a>(&'a self, authoritative: &'a T) -> &'a T {
        self.get().unwrap_or(authoritative)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AckedSeq {
    acked: u64,
    pending: Vec<u64>,
}

impl AckedSeq {
    pub const fn new() -> Self { Self { acked: 0, pending: Vec::new() } }

    pub fn acknowledge(&mut self, seq: u64, earliest_pending: Option<u64>) {
        if seq > 0 {
            if earliest_pending.is_none_or(|pending| seq < pending) {
                self.acked = self.acked.max(seq);
            } else {
                self.pending.push(seq);
            }
        }
        self.reconcile(earliest_pending);
    }

    pub fn reconcile(&mut self, earliest_pending: Option<u64>) {
        let mut next = self.acked;
        self.pending.retain(|&seq| {
            if earliest_pending.is_none_or(|pending| seq < pending) {
                next = next.max(seq);
                false
            } else {
                true
            }
        });
        self.acked = next;
    }

    pub fn get(&self) -> u64 {
        self.acked
    }
}

pub fn click_button_pointer<I>(event: &PointerEvent, on_click: impl FnOnce() -> I) -> Update<I> {
    button_pointer_update(event, || Update::intent(on_click()))
}

pub fn button_pointer_update<I>(event: &PointerEvent, on_click: impl FnOnce() -> Update<I>) -> Update<I> {
    let update = event.activation().map_or_else(Update::consumed, |_| Update { consumed: true, ..on_click() });
    match event.phase {
        PointerPhase::Down => update.with_capture(),
        PointerPhase::Move => Update::consumed(),
        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => update.with_release(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureCursorPolicy { PressedTarget, UnderPointer, Fixed(CursorIcon) }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureTransition {
    #[default]
    Unchanged,
    Started(PointerSource, CaptureCursorPolicy),
    Released(PointerSource),
    Cancelled(PointerSource),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContactLane {
    Mouse = 0,
    Pen = 1,
    Touch = 2,
}

impl ContactLane {
    pub const COUNT: usize = 3;
    pub const ALL: [Self; Self::COUNT] = [Self::Mouse, Self::Pen, Self::Touch];
    pub const PRIORITY: [Self; Self::COUNT] = [Self::Pen, Self::Mouse, Self::Touch];

    pub const fn of(source: PointerSource) -> Self {
        match source {
            PointerSource::Mouse { .. } => Self::Mouse,
            PointerSource::Pen { .. } => Self::Pen,
            PointerSource::Touch { .. } => Self::Touch,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PalmPolicy {
    #[default]
    PenAware,
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchDecision {
    Allow,
    Suppress,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactArbiter {
    policy: PalmPolicy,
    pen_seen: bool,
    pen_hovering: bool,
    pen_contacts: Vec<u64>,
    active_touches: Vec<u64>,
    suppressed_touches: Vec<u64>,
}

impl ContactArbiter {
    pub fn new(policy: PalmPolicy) -> Self {
        Self { policy, ..Self::default() }
    }

    pub fn policy(&self) -> PalmPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: PalmPolicy) {
        self.policy = policy;
        if policy == PalmPolicy::Disabled {
            self.suppressed_touches.clear();
        }
    }

    pub fn pen_seen(&self) -> bool {
        self.pen_seen
    }

    pub fn set_pen_seen(&mut self, seen: bool) {
        self.pen_seen = seen;
    }

    pub fn pen_active(&self) -> bool {
        !self.pen_contacts.is_empty()
    }

    pub fn pen_hovering(&self) -> bool {
        self.pen_hovering
    }

    pub fn pen_engaged(&self) -> bool {
        self.pen_active() || self.pen_hovering
    }

    pub fn is_touch_suppressed(&self, id: u64) -> bool {
        self.suppressed_touches.contains(&id)
    }

    pub fn will_suppress_touch(&self, id: u64, phase: PointerPhase) -> bool {
        if self.suppressed_touches.contains(&id) {
            return true;
        }
        phase == PointerPhase::Down && self.policy == PalmPolicy::PenAware && self.pen_engaged()
    }

    pub fn observe_hover(&mut self, source: Option<PointerSource>, present: bool) {
        match source {
            Some(PointerSource::Pen { .. }) => {
                if present {
                    self.pen_seen = true;
                    self.pen_hovering = true;
                } else {
                    self.pen_hovering = false;
                }
            }
            Some(PointerSource::Mouse { .. }) => {
                if present {
                    self.pen_hovering = false;
                }
            }
            None if !present => {
                self.pen_hovering = false;
            }
            _ => {}
        }
    }

    pub fn on_pen_event(&mut self, tool_id: u64, phase: PointerPhase) -> bool {
        self.pen_seen = true;
        match phase {
            PointerPhase::Down => {
                self.pen_hovering = false;
                if !self.pen_contacts.contains(&tool_id) {
                    self.pen_contacts.push(tool_id);
                }
                if self.policy == PalmPolicy::PenAware {
                    for id in self.active_touches.drain(..) {
                        if !self.suppressed_touches.contains(&id) {
                            self.suppressed_touches.push(id);
                        }
                    }
                    return true;
                }
                false
            }
            PointerPhase::Move => {
                if !self.pen_contacts.contains(&tool_id) {
                    self.pen_contacts.push(tool_id);
                }
                false
            }
            PointerPhase::Up => {
                self.pen_contacts.retain(|id| *id != tool_id);
                false
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.pen_contacts.retain(|id| *id != tool_id);
                self.pen_hovering = false;
                false
            }
        }
    }

    pub fn on_mouse_down(&mut self) {
        self.pen_hovering = false;
    }

    pub fn suppress_touch(&mut self, id: u64) {
        self.active_touches.retain(|known| *known != id);
        if !self.suppressed_touches.contains(&id) {
            self.suppressed_touches.push(id);
        }
    }

    pub fn admit_touch(&mut self, id: u64, phase: PointerPhase) -> TouchDecision {
        if self.suppressed_touches.contains(&id) {
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave) {
                self.suppressed_touches.retain(|known| *known != id);
            }
            return TouchDecision::Suppress;
        }
        match phase {
            PointerPhase::Down => {
                if self.policy == PalmPolicy::PenAware && self.pen_engaged() {
                    self.suppress_touch(id);
                    return TouchDecision::Suppress;
                }
                if !self.active_touches.contains(&id) {
                    self.active_touches.push(id);
                }
                TouchDecision::Allow
            }
            PointerPhase::Move => TouchDecision::Allow,
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                self.active_touches.retain(|known| *known != id);
                TouchDecision::Allow
            }
        }
    }

    pub fn reset_touches(&mut self) {
        self.active_touches.clear();
        self.suppressed_touches.clear();
    }

    pub fn end_pens(&mut self) {
        self.pen_contacts.clear();
        self.pen_hovering = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActiveCapture<K> {
    owner: K,
    source: PointerSource,
    current: [f32; 2],
    viewport: [f32; 2],
    modifiers: KeyModifiers,
    deferred_touch_press: bool,
}

impl<K> ActiveCapture<K> {
    pub(crate) fn cancel_event_at(&self, device_ns: u64, now_ns: u64, window_leave: bool) -> PointerEvent {
        PointerEvent::from_source(
            self.source,
            PointerPhase::Cancel,
            self.current,
            self.viewport,
            now_ns,
        )
        .with_device_ns(device_ns)
        .with_window_leave(window_leave)
        .with_modifiers(self.modifiers)
    }

    pub(crate) fn cancel_event(&self, now_ns: u64) -> PointerEvent {
        self.cancel_event_at(now_ns, now_ns, false)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct InputDispatcher<K> {
    captures: [Option<ActiveCapture<K>>; ContactLane::COUNT],
}

impl<K> Default for InputDispatcher<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> InputDispatcher<K> {
    pub(crate) fn new() -> Self {
        Self { captures: [None, None, None] }
    }

    pub(crate) fn has_capture(&self) -> bool {
        self.captures.iter().any(Option::is_some)
    }

    pub(crate) fn has_lane_capture(&self, lane: ContactLane) -> bool {
        self.captures[lane.index()].is_some()
    }

    pub(crate) fn has_pointer_lane_capture(&self) -> bool {
        self.captures[ContactLane::Mouse.index()].is_some() || self.captures[ContactLane::Pen.index()].is_some()
    }

    pub(crate) fn shows_press_in(&self, lane: ContactLane) -> bool {
        self.captures[lane.index()].as_ref().is_none_or(|c| !c.deferred_touch_press)
    }

    pub fn captured_owner(&self) -> Option<K>
    where
        K: Clone,
    {
        ContactLane::PRIORITY
            .into_iter()
            .find_map(|lane| self.captures[lane.index()].as_ref().map(|c| c.owner.clone()))
    }

    pub(crate) fn captured_owner_in(&self, lane: ContactLane) -> Option<K>
    where
        K: Clone,
    {
        self.captures[lane.index()].as_ref().map(|c| c.owner.clone())
    }

    pub(crate) fn captured_owners(&self) -> impl Iterator<Item = &K> {
        self.captures.iter().flatten().map(|c| &c.owner)
    }

    pub(crate) fn take_capture_source_for(&mut self, owner: &K) -> Option<(ContactLane, PointerSource)>
    where
        K: PartialEq,
    {
        for lane in ContactLane::PRIORITY {
            if self.captures[lane.index()].as_ref().is_some_and(|c| &c.owner == owner) {
                return self.captures[lane.index()].take().map(|cap| (lane, cap.source));
            }
        }
        None
    }

    pub(crate) fn clear_capture_if(&mut self, mut pred: impl FnMut(&K) -> bool) -> bool {
        let mut cleared = false;
        for slot in &mut self.captures {
            if slot.as_ref().is_some_and(|c| pred(&c.owner)) {
                *slot = None;
                cleared = true;
            }
        }
        cleared
    }

    pub(crate) fn cancel_lane_with<I>(
        &mut self,
        lane: ContactLane,
        device_ns: u64,
        now_ns: u64,
        window_leave: bool,
        cancel_fn: impl FnOnce(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        let Some(cap) = self.captures[lane.index()].take() else {
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        let ev = cap.cancel_event_at(device_ns, now_ns, window_leave);
        (cancel_fn(cap.owner, &ev), CaptureTransition::Cancelled(cap.source))
    }

    #[cfg(test)]
    pub(crate) fn cancel_lane<I>(
        &mut self,
        lane: ContactLane,
        now_ns: u64,
        cancel_fn: impl FnOnce(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        self.cancel_lane_with(lane, now_ns, now_ns, false, cancel_fn)
    }

    #[cfg(test)]
    pub(crate) fn cancel_active<I>(
        &mut self,
        now_ns: u64,
        mut cancel_fn: impl FnMut(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        let mut combined = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        for lane in ContactLane::PRIORITY {
            let (upd, tr) = self.cancel_lane(lane, now_ns, |owner, ev| cancel_fn(owner, ev));
            combined.merge(upd);
            if transition == CaptureTransition::Unchanged && tr != CaptureTransition::Unchanged {
                transition = tr;
            }
        }
        (combined, transition)
    }

    #[cfg(test)]
    pub(crate) fn on_popup_opened<I>(
        &mut self,
        now_ns: u64,
        cancel_fn: impl FnMut(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        self.cancel_active(now_ns, cancel_fn)
    }

    pub(crate) fn dispatch_pointer<I>(
        &mut self,
        event: &PointerEvent,
        hit_owner: Option<K>,
        mut route_fn: impl FnMut(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where K: Clone {
        let slot = &mut self.captures[ContactLane::of(event.source).index()];
        match event.phase {
            PointerPhase::Down => {
                if matches!(
                    event.source,
                    PointerSource::Mouse { button }
                        if !matches!(button, MouseButton::Primary | MouseButton::Middle)
                ) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                if event.source.is_touch() && slot.is_some() {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let mut combined = Update::ignored();
                let mut cancelled_stale = None;
                if let Some(stale) = slot.take() {
                    let cancel_ev = stale.cancel_event(event.now_ns);
                    cancelled_stale = Some(stale.source);
                    combined.merge(route_fn(stale.owner, &cancel_ev));
                }
                let Some(owner) = hit_owner else {
                    let transition = cancelled_stale
                        .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled);
                    return (combined, transition);
                };
                let resp = route_fn(owner.clone(), event);
                let transition = if resp.requests_capture() {
                    *slot = Some(ActiveCapture {
                        owner, source: event.source, current: event.pos, viewport: event.viewport,
                        modifiers: event.modifiers,
                        deferred_touch_press: event.source.is_touch() && resp.capture == CaptureAction::Scroll,
                    });
                    CaptureTransition::Started(event.source, match resp.capture {
                        CaptureAction::FollowPointerCursor => CaptureCursorPolicy::UnderPointer,
                        CaptureAction::FixedCursor(icon) => CaptureCursorPolicy::Fixed(icon),
                        _ => CaptureCursorPolicy::PressedTarget,
                    })
                } else {
                    cancelled_stale
                        .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled)
                };
                combined.merge(resp);
                (combined, transition)
            }
            PointerPhase::Move => {
                let Some(cap) = slot.as_mut() else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                if !cap.source.matches_continuation(event.source) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                cap.current = event.pos;
                cap.viewport = event.viewport;
                cap.modifiers = event.modifiers;
                let owner = cap.owner.clone();
                let resp = route_fn(owner, event);
                if resp.capture == CaptureAction::Release {
                    let src = slot.take().unwrap().source;
                    return (resp, CaptureTransition::Released(src));
                }
                (resp, CaptureTransition::Unchanged)
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                let Some(cap) = slot.as_ref() else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                if !cap.source.matches_continuation(event.source) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let cap = slot.take().unwrap();
                let resp = route_fn(cap.owner, event);
                let transition = if event.phase == PointerPhase::Up {
                    CaptureTransition::Released(cap.source)
                } else {
                    CaptureTransition::Cancelled(cap.source)
                };
                (resp, transition)
            }
            PointerPhase::Leave => {
                if slot
                    .as_ref()
                    .is_none_or(|cap| !cap.source.matches_continuation(event.source))
                {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let cap = slot.take().unwrap();
                let leave_ev = PointerEvent::from_source(
                    cap.source,
                    PointerPhase::Leave,
                    event.pos,
                    event.viewport,
                    event.now_ns,
                )
                .with_device_ns(event.device_ns)
                .with_window_leave(true)
                .with_modifiers(event.modifiers);
                (route_fn(cap.owner, &leave_ev), CaptureTransition::Cancelled(cap.source))
            }
        }
    }
}
