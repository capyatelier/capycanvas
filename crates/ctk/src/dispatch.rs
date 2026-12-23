use std::cell::Cell;

use ctk_scene::CursorIcon;

use crate::motion::ScrollFlingAnim;
use crate::text_edit::KeyModifiers;
use crate::update::{PressGrant, Update};
use crate::widget::scrollbar::ScrollAreaKey;

pub const DEFAULT_DOUBLE_CLICK_NS: u64 = contact_gestures::DEFAULT_DOUBLE_CLICK_NS;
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

pub type ContactDevice = contact_gestures::TapDevice;

impl PointerSource {
    pub const fn contact_device(self) -> Option<ContactDevice> {
        match self.tap_device_and_id() { Some((device, _)) => Some(device), None => None }
    }

    pub(crate) const fn tap_device_and_id(self) -> Option<(contact_gestures::TapDevice, u64)> {
        match self {
            Self::Mouse { button: MouseButton::Primary } => Some((contact_gestures::TapDevice::Mouse, 0)),
            Self::Mouse { .. } => None,
            Self::Pen { tool_id } => Some((contact_gestures::TapDevice::Pen, tool_id)),
            Self::Touch { id } => Some((contact_gestures::TapDevice::Touch, id)),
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

impl From<contact_gestures::Phase> for PointerPhase {
    fn from(phase: contact_gestures::Phase) -> Self {
        use contact_gestures::Phase as P;
        match phase { P::Down => Self::Down, P::Move => Self::Move, P::Up => Self::Up, P::Cancel => Self::Cancel }
    }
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
    pub display_density: crate::DisplayDensity,
    window_leave: bool,
    palm: PalmTouch,
    activation: Option<Activation>,
    container: Option<ContainerDrag>,
    click_count: u8,
    double_click_origins: Option<([f32; 2], [f32; 2])>,
    double_click_key: Option<u64>,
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
            display_density: crate::DisplayDensity::DEFAULT,
            window_leave: false, palm: PalmTouch::NONE, activation: None, container: None, click_count: 0, double_click_origins: None, double_click_key: None,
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

    pub const fn with_palm(mut self, palm: PalmTouch) -> Self { self.palm = palm; self }

    pub const fn palm(&self) -> PalmTouch { self.palm }

    pub const fn with_double_click(mut self, policy: DoubleClickPolicy) -> Self {
        self.double_click = policy;
        self
    }

    pub const fn with_display_density(mut self, density: crate::DisplayDensity) -> Self {
        self.display_density = density;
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

    pub const fn control_double_tap_ns(&self) -> u64 {
        if matches!(self.source, PointerSource::Mouse { .. }) { self.double_click.interval_ns } else { self.policy.double_tap_ns() }
    }

    pub const fn double_click_first(&self) -> Option<[f32; 2]> {
        match self.double_click_origins { Some((first, _)) => Some(first), None => None }
    }

    pub const fn double_click_second(&self) -> Option<[f32; 2]> {
        match self.double_click_origins { Some((_, second)) => Some(second), None => None }
    }

    pub const fn double_click_origins(&self) -> Option<([f32; 2], [f32; 2])> { self.double_click_origins }

    pub const fn double_click_key(&self) -> Option<u64> { self.double_click_key }

    pub(crate) fn with_tap_hit(mut self, click_count: u8, first: [f32; 2], second: [f32; 2]) -> Self {
        self.click_count = click_count;
        self.double_click_origins = Some((first, second));
        self
    }

    pub(crate) fn with_tap_key(mut self, key: Option<u64>) -> Self {
        self.double_click_key = key;
        self
    }

    pub(crate) fn delivered(
        &self,
        activated: bool,
        container: Option<ContainerHandle>,
        click_count: u8,
        double_click_origins: Option<([f32; 2], [f32; 2])>,
    ) -> Self {
        Self {
            press_grant: Cell::new(self.press_grant.take()),
            activation: activated.then_some(Activation(())),
            container: container.map(ContainerDrag),
            click_count,
            double_click_origins,
            ..self.with_phase(self.phase)
        }
    }

    pub(crate) fn held_at(&self, now_ns: u64) -> Self {
        Self { now_ns, ..self.with_phase(PointerPhase::Move) }
    }

    pub fn cancelled(&self) -> Self {
        self.with_phase(PointerPhase::Cancel)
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
            policy: self.policy, double_click: self.double_click, display_density: self.display_density, window_leave: false, palm: self.palm,
            activation: None, container: None, click_count: 0, double_click_origins: None, double_click_key: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TapRole {
    #[default]
    Control,
    Text,
    Title,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MultiTap {
    #[default]
    Target,
    Within { finger: f32, precise: f32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TapBinding {
    pub role: TapRole,
    pub mode: MultiTap,
    pub key: Option<u64>,
}

impl TapBinding {
    pub const CONTROL: Self = Self { role: TapRole::Control, mode: MultiTap::Target, key: None };
    pub const TEXT: Self = Self { role: TapRole::Text, mode: MultiTap::Target, key: None };
    pub const TITLE: Self = Self { role: TapRole::Title, mode: MultiTap::Target, key: None };

    pub const fn keyed(mut self, key: u64) -> Self {
        self.key = Some(key);
        self
    }

    pub const fn within(mut self, finger: f32, precise: f32) -> Self {
        self.mode = MultiTap::Within { finger, precise };
        self
    }

    pub(crate) fn resolve_spec(
        self, source: PointerSource, viewport: [f32; 2], policy: contact_gestures::Policy, double_click: DoubleClickPolicy,
    ) -> contact_gestures::TapSpec {
        use contact_gestures::{MIN_DOUBLE_TAP_NS, TapClock, TapSlop};
        let is_mouse = matches!(source, PointerSource::Mouse { .. });
        let control_dist = DoubleClickPolicy::control_distance(viewport);
        let (clock, min_gap_ns, max_gap_ns, distance, slop, max_count) = match (self.role, is_mouse) {
            (TapRole::Control, false) => {
                let distance = match self.mode {
                    MultiTap::Target => control_dist,
                    MultiTap::Within { finger, precise } => (if source.is_touch() { finger } else { precise }).min(control_dist),
                };
                (TapClock::UpToDown, MIN_DOUBLE_TAP_NS, policy.double_tap_ns(), distance, TapSlop::Inclusive(policy.slop), 2)
            }
            (TapRole::Control, true) => {
                let distance = match self.mode { MultiTap::Target => control_dist, MultiTap::Within { precise, .. } => precise };
                (TapClock::UpToUp, 0, double_click.interval_ns, distance, TapSlop::None, 2)
            }
            (TapRole::Text, false) => (TapClock::UpToDown, MIN_DOUBLE_TAP_NS, policy.double_tap_ns(), control_dist, TapSlop::Inclusive(policy.slop), 0),
            (TapRole::Text, true) => (TapClock::DownToDown, 0, double_click.interval_ns, DEFAULT_DOUBLE_CLICK_DIST, TapSlop::Strict(policy.slop), 0),
            (TapRole::Title, false) => (TapClock::UpToDown, MIN_DOUBLE_TAP_NS, policy.double_tap_ns(), control_dist, TapSlop::Inclusive(policy.slop), 2),
            (TapRole::Title, true) => (TapClock::DownToDown, 0, double_click.interval_ns, double_click.distance, TapSlop::None, 2),
        };
        contact_gestures::TapSpec { clock, min_gap_ns, max_gap_ns, max_hold_ns: policy.hold_ns(), distance, inclusive_distance: false, slop, max_count }
    }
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
    pub fn control_distance(viewport: [f32; 2]) -> f32 {
        if viewport[0].min(viewport[1]) >= LARGE_WINDOW_SHORT_SIDE
            && viewport[0].max(viewport[1]) >= LARGE_WINDOW_LONG_SIDE
        { LARGE_CONTROL_DOUBLE_TAP_DIST } else { CONTROL_DOUBLE_TAP_DIST }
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
        PointerPhase::Down => Update { button_press: true, ..update.with_capture() },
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

pub const PEN_RECENT_NS: u64 = 1_000_000_000;
pub const PALM_ZONE_RADIUS_MM: f32 = 120.0;
pub const PALM_ZONE_SHORT_SIDE_FRACTION: f32 = 0.4;
pub const NOMINAL_PT_PER_MM: f32 = 4.4;
pub const PEN_TILT_HAND_THRESHOLD_RAD: f32 = 10.0 * std::f32::consts::PI / 180.0;
pub const RIGHT_HAND_ZONE_START_DEG: f32 = 270.0;
pub const RIGHT_HAND_ZONE_END_DEG: f32 = 30.0;
pub const LEFT_HAND_ZONE_START_DEG: f32 = 100.0;
pub const LEFT_HAND_ZONE_END_DEG: f32 = 270.0;
pub const UNKNOWN_HAND_ZONE_START_DEG: f32 = 210.0;
pub const UNKNOWN_HAND_ZONE_END_DEG: f32 = 330.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DrawingHand { #[default] Auto, Left, Right }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PalmPolicy {
    pub drawing_hand: DrawingHand,
    pub ignore_fingers_on_controls: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PalmTouch {
    pub pen_recent: bool,
    pub controls_ignored: bool,
}

impl PalmTouch {
    pub const NONE: Self = Self { pen_recent: false, controls_ignored: false };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TouchRisk { #[default] Standard, AlwaysAllowFinger }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PalmGeometry { pub viewport: [f32; 2], pub pt_per_mm: Option<f32> }

impl PalmGeometry {
    pub const fn new(viewport: [f32; 2], pt_per_mm: Option<f32>) -> Self { Self { viewport, pt_per_mm } }

    pub fn radius_pt(self) -> f32 {
        let pt_per_mm = self.pt_per_mm.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(NOMINAL_PT_PER_MM);
        let mm_radius = PALM_ZONE_RADIUS_MM * pt_per_mm;
        let short_side = self.viewport[0].min(self.viewport[1]);
        if short_side.is_finite() && short_side > 0.0 { mm_radius.min(short_side * PALM_ZONE_SHORT_SIDE_FRACTION) } else { mm_radius }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchDecision { Allow, Suppress }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenTouchAction { Continue, Cancel, CancelKeepView }

#[derive(Clone, Copy, Debug, PartialEq)]
struct PenPose { pos: [f32; 2], auto_hand: Option<DrawingHand> }

fn auto_hand_from_tilt([tx, ty]: [f32; 2]) -> Option<DrawingHand> {
    (tx.is_finite() && ty.is_finite() && tx.abs() > PEN_TILT_HAND_THRESHOLD_RAD)
        .then_some(if tx > 0.0 { DrawingHand::Right } else { DrawingHand::Left })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownSuppression { Allow, Plain, Anchor, GraceRest }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContactArbiter {
    policy: PalmPolicy,
    pen_seen: bool,
    pen_hovering: bool,
    pen_contacts: Vec<u64>,
    active_touches: Vec<u64>,
    suppressed_touches: Vec<u64>,
    anchors: Vec<u64>,
    grace_resters: Vec<u64>,
    last_pen_ns: Option<u64>,
    last_pen: Option<PenPose>,
}

impl ContactArbiter {
    pub fn new(policy: PalmPolicy) -> Self { Self { policy, ..Self::default() } }
    pub fn policy(&self) -> PalmPolicy { self.policy }
    pub fn set_policy(&mut self, policy: PalmPolicy) { self.policy = policy; }
    pub fn pen_seen(&self) -> bool { self.pen_seen }
    pub fn set_pen_seen(&mut self, seen: bool) { self.pen_seen = seen; }
    pub fn pen_active(&self) -> bool { !self.pen_contacts.is_empty() }
    pub fn is_touch_suppressed(&self, id: u64) -> bool { self.suppressed_touches.contains(&id) }
    pub fn controls_ignored(&self) -> bool { self.pen_seen && self.policy.ignore_fingers_on_controls }

    pub fn pen_recent(&self, now_ns: u64) -> bool {
        self.pen_seen && (self.pen_active() || self.pen_hovering || !self.anchors.is_empty()
            || !self.grace_resters.is_empty()
            || self.last_pen_ns.is_some_and(|t| now_ns.saturating_sub(t) < PEN_RECENT_NS))
    }

    pub fn pen_recent_until_ns(&self) -> u64 {
        if !self.pen_seen { return 0; }
        if self.pen_active() || self.pen_hovering || !self.anchors.is_empty() || !self.grace_resters.is_empty() {
            return u64::MAX;
        }
        self.last_pen_ns.map_or(0, |t| t.saturating_add(PEN_RECENT_NS))
    }

    pub fn in_palm_zone(&self, pos: [f32; 2], geometry: PalmGeometry) -> bool {
        let Some(pen) = self.last_pen else { return false };
        if !pos.iter().chain(&pen.pos).all(|v| v.is_finite()) { return false; }
        let (dx, dy) = (pos[0] - pen.pos[0], pos[1] - pen.pos[1]);
        let dist = dx.hypot(dy);
        if dist > geometry.radius_pt() { return false; }
        if dist == 0.0 { return true; }
        let hand = match self.policy.drawing_hand { DrawingHand::Auto => pen.auto_hand, fixed => Some(fixed) };
        let angle = (-dy).atan2(dx).to_degrees().rem_euclid(360.0);
        match hand {
            Some(DrawingHand::Right) => angle >= RIGHT_HAND_ZONE_START_DEG || angle <= RIGHT_HAND_ZONE_END_DEG,
            Some(DrawingHand::Left) => (LEFT_HAND_ZONE_START_DEG..=LEFT_HAND_ZONE_END_DEG).contains(&angle),
            None | Some(DrawingHand::Auto) => (UNKNOWN_HAND_ZONE_START_DEG..=UNKNOWN_HAND_ZONE_END_DEG).contains(&angle),
        }
    }

    fn note_pen_time(&mut self, time_ns: u64) {
        self.last_pen_ns = Some(self.last_pen_ns.map_or(time_ns, |prev| prev.max(time_ns)));
    }

    fn record_pen_pose(&mut self, pos: [f32; 2], tilt: Option<[f32; 2]>, keep_hand: bool, time_ns: u64) {
        self.note_pen_time(time_ns);
        let prev = self.last_pen.and_then(|pen| pen.auto_hand);
        let auto_hand = match tilt {
            Some(tilt) if keep_hand => auto_hand_from_tilt(tilt).or(prev),
            Some(tilt) => auto_hand_from_tilt(tilt),
            None => prev,
        };
        self.last_pen = Some(PenPose { pos, auto_hand });
    }

    fn classify_down(&self, pos: Option<[f32; 2]>, time_ns: u64, geometry: PalmGeometry, risk: TouchRisk) -> DownSuppression {
        let in_zone = pos.is_some_and(|p| self.in_palm_zone(p, geometry));
        if self.pen_active() {
            return if in_zone { DownSuppression::Anchor } else { DownSuppression::Plain };
        }
        if self.pen_recent(time_ns) && in_zone {
            return if self.pen_hovering { DownSuppression::Anchor } else { DownSuppression::GraceRest };
        }
        if self.controls_ignored() && risk != TouchRisk::AlwaysAllowFinger {
            DownSuppression::Plain
        } else {
            DownSuppression::Allow
        }
    }

    fn classify_active_touches(&mut self, cancel_outside: bool, geometry: PalmGeometry, touches: &[(u64, [f32; 2])]) -> Vec<(u64, PenTouchAction)> {
        let mut actions = Vec::with_capacity(touches.len());
        for &(id, pos) in touches {
            if self.in_palm_zone(pos, geometry) {
                self.suppress_touch(id);
                self.grace_resters.retain(|&known| known != id);
                if !self.anchors.contains(&id) { self.anchors.push(id); }
                actions.push((id, PenTouchAction::Cancel));
            } else if cancel_outside {
                self.suppress_touch(id);
                actions.push((id, PenTouchAction::CancelKeepView));
            } else {
                actions.push((id, PenTouchAction::Continue));
            }
        }
        actions
    }

    pub fn observe_pen_hover(&mut self, pos: [f32; 2], tilt: Option<[f32; 2]>, time_ns: u64) {
        self.pen_seen = true;
        if !self.pen_active() { self.pen_hovering = true; }
        self.record_pen_pose(pos, tilt, false, time_ns);
    }

    pub fn observe_pen_hover_with_touches(&mut self, pos: [f32; 2], tilt: Option<[f32; 2]>, time_ns: u64, geometry: PalmGeometry, touches: &[(u64, [f32; 2])]) -> Vec<(u64, PenTouchAction)> {
        let entry = !self.pen_hovering && !self.pen_active();
        self.observe_pen_hover(pos, tilt, time_ns);
        if entry { self.classify_active_touches(false, geometry, touches) } else { Vec::new() }
    }

    pub fn on_pen_down(&mut self, tool_id: u64, pos: [f32; 2], tilt: Option<[f32; 2]>, time_ns: u64, geometry: PalmGeometry, touches: &[(u64, [f32; 2])]) -> Vec<(u64, PenTouchAction)> {
        self.on_pen_event(tool_id, PointerPhase::Down, Some(pos), tilt, time_ns);
        self.classify_active_touches(true, geometry, touches)
    }

    pub fn end_pen_hover(&mut self, time_ns: u64) {
        if self.pen_hovering { self.pen_hovering = false; self.note_pen_time(time_ns); }
    }

    pub fn on_pen_event(&mut self, tool_id: u64, phase: PointerPhase, pos: Option<[f32; 2]>, tilt: Option<[f32; 2]>, time_ns: u64) -> bool {
        let ending = matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave);
        let was_active = self.pen_contacts.contains(&tool_id) || self.pen_hovering;
        let real_use = pos.is_some() || !matches!(phase, PointerPhase::Cancel | PointerPhase::Leave) || was_active;
        if real_use { self.pen_seen = true; }
        if let Some(pos) = pos {
            self.record_pen_pose(pos, tilt, ending, time_ns);
        } else if real_use {
            self.note_pen_time(time_ns);
        }
        match phase {
            PointerPhase::Down => {
                self.pen_hovering = false;
                if !self.pen_contacts.contains(&tool_id) { self.pen_contacts.push(tool_id); }
                for id in self.active_touches.drain(..) {
                    if !self.suppressed_touches.contains(&id) { self.suppressed_touches.push(id); }
                }
                return true;
            }
            PointerPhase::Move => if !self.pen_contacts.contains(&tool_id) { self.pen_contacts.push(tool_id); }
            PointerPhase::Up => self.pen_contacts.retain(|id| *id != tool_id),
            PointerPhase::Cancel | PointerPhase::Leave => { self.pen_contacts.retain(|id| *id != tool_id); self.pen_hovering = false; }
        }
        false
    }

    pub fn suppress_touch(&mut self, id: u64) {
        self.active_touches.retain(|&known| known != id);
        if !self.suppressed_touches.contains(&id) { self.suppressed_touches.push(id); }
    }

    pub fn admit_touch(&mut self, id: u64, phase: PointerPhase, pos: Option<[f32; 2]>, time_ns: u64, geometry: PalmGeometry, risk: TouchRisk) -> TouchDecision {
        if self.suppressed_touches.contains(&id) {
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave) {
                self.suppressed_touches.retain(|known| *known != id);
                self.grace_resters.retain(|known| *known != id);
                if self.anchors.contains(&id) { self.anchors.retain(|known| *known != id); self.note_pen_time(time_ns); }
            }
            return TouchDecision::Suppress;
        }
        match phase {
            PointerPhase::Down => {
                match self.classify_down(pos, time_ns, geometry, risk) {
                    DownSuppression::Allow => {}
                    suppression => {
                        self.suppress_touch(id);
                        if suppression == DownSuppression::Anchor && !self.anchors.contains(&id) {
                            self.anchors.push(id);
                        } else if suppression == DownSuppression::GraceRest && !self.grace_resters.contains(&id) {
                            self.grace_resters.push(id);
                        }
                        return TouchDecision::Suppress;
                    }
                }
                if !self.active_touches.contains(&id) { self.active_touches.push(id); }
                TouchDecision::Allow
            }
            PointerPhase::Move => TouchDecision::Allow,
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                self.active_touches.retain(|&known| known != id);
                TouchDecision::Allow
            }
        }
    }

    pub fn cancel_touches(&mut self, time_ns: u64) {
        if !self.anchors.is_empty() { self.note_pen_time(time_ns); }
        self.reset_touches();
    }

    pub fn reset_touches(&mut self) {
        self.active_touches.clear();
        self.suppressed_touches.clear();
        self.anchors.clear();
        self.grace_resters.clear();
    }

    pub fn end_live_pens(&mut self, time_ns: u64) {
        if !self.pen_contacts.is_empty() || self.pen_hovering {
            self.note_pen_time(time_ns);
        }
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
    exclusive_touch: bool,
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

    pub(crate) fn has_exclusive_touch_capture(&self) -> bool {
        self.captures[ContactLane::Touch.index()].as_ref().is_some_and(|c| c.exclusive_touch)
    }

    pub(crate) fn matches_capture_in(&self, lane: ContactLane, source: PointerSource) -> bool {
        self.captures[lane.index()].as_ref().is_some_and(|c| c.source.matches_continuation(source))
    }

    pub(crate) fn mark_touch_exclusive(&mut self) {
        if let Some(cap) = self.captures[ContactLane::Touch.index()].as_mut() {
            cap.exclusive_touch = true;
        }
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

    fn install_capture(
        &mut self,
        lane: ContactLane,
        owner: K,
        event: &PointerEvent,
        deferred_touch_press: bool,
        cursor: CaptureCursorPolicy,
    ) -> CaptureTransition {
        self.captures[lane.index()] = Some(ActiveCapture {
            owner,
            source: event.source,
            current: event.pos,
            viewport: event.viewport,
            modifiers: event.modifiers,
            deferred_touch_press,
            exclusive_touch: false,
        });
        CaptureTransition::Started(event.source, cursor)
    }

    pub(crate) fn start_capture(&mut self, lane: ContactLane, owner: K, event: &PointerEvent) -> CaptureTransition {
        self.install_capture(lane, owner, event, event.source.is_touch(), CaptureCursorPolicy::PressedTarget)
    }

    pub(crate) fn update_capture(&mut self, lane: ContactLane, event: &PointerEvent) {
        if let Some(cap) = self.captures[lane.index()].as_mut() {
            cap.current = event.pos;
            cap.viewport = event.viewport;
            cap.modifiers = event.modifiers;
        }
    }

    pub(crate) fn release_capture(&mut self, lane: ContactLane, cancelled: bool) -> CaptureTransition {
        match self.captures[lane.index()].take() {
            Some(cap) if cancelled => CaptureTransition::Cancelled(cap.source),
            Some(cap) => CaptureTransition::Released(cap.source),
            None => CaptureTransition::Unchanged,
        }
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
        let lane = ContactLane::of(event.source);
        match event.phase {
            PointerPhase::Down => {
                if matches!(
                    event.source,
                    PointerSource::Mouse { button }
                        if !matches!(button, MouseButton::Primary | MouseButton::Middle)
                ) {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                if event.source.is_touch() && self.captures[lane.index()].is_some() {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                let mut combined = Update::ignored();
                let mut cancelled_stale = None;
                if let Some(stale) = self.captures[lane.index()].take() {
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
                    let cursor = match resp.capture {
                        CaptureAction::FollowPointerCursor => CaptureCursorPolicy::UnderPointer,
                        CaptureAction::FixedCursor(icon) => CaptureCursorPolicy::Fixed(icon),
                        _ => CaptureCursorPolicy::PressedTarget,
                    };
                    self.install_capture(
                        lane,
                        owner,
                        event,
                        event.source.is_touch() && resp.capture == CaptureAction::Scroll,
                        cursor,
                    )
                } else {
                    cancelled_stale
                        .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled)
                };
                combined.merge(resp);
                (combined, transition)
            }
            PointerPhase::Move => {
                let Some(owner) = self.captures[lane.index()]
                    .as_ref()
                    .filter(|cap| cap.source.matches_continuation(event.source))
                    .map(|cap| cap.owner.clone())
                else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                self.update_capture(lane, event);
                let resp = route_fn(owner, event);
                if resp.capture == CaptureAction::Release {
                    let tr = self.release_capture(lane, false);
                    return (resp, tr);
                }
                (resp, CaptureTransition::Unchanged)
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                let Some(owner) = self.captures[lane.index()]
                    .as_ref()
                    .filter(|cap| cap.source.matches_continuation(event.source))
                    .map(|cap| cap.owner.clone())
                else {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                };
                let tr = self.release_capture(lane, event.phase != PointerPhase::Up);
                let resp = route_fn(owner, event);
                (resp, tr)
            }
            PointerPhase::Leave => {
                let slot = &mut self.captures[lane.index()];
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
