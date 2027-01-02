use std::cell::Cell;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use ctk_scene::CursorIcon;

use crate::motion::ScrollFlingAnim;
use crate::scroll_swipe::ScrollGesture;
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

    pub const fn pointer_kind(self) -> ctk_scene::HitPointerKind {
        match self { Self::Mouse { .. } => ctk_scene::HitPointerKind::Mouse, Self::Touch { .. } => ctk_scene::HitPointerKind::Touch, Self::Pen { .. } => ctk_scene::HitPointerKind::Pen }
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

    pub const fn held_preview_filter(self) -> ctk_scene::HitPointerFilter {
        if self.is_touch() { ctk_scene::HitPointerFilter::NonPen } else { ctk_scene::HitPointerFilter::All }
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
pub struct PressId {
    pub source: PointerSource,
    pub serial: NonZeroU64,
}

impl PressId {
    pub fn alloc(source: PointerSource) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { source, serial: NonZeroU64::new(NEXT.fetch_add(1, Ordering::Relaxed)).unwrap() }
    }
    pub const fn lane(self) -> ContactLane { ContactLane::of(self.source) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressMap<T> { entries: Vec<(PressId, T)> }

impl<T> Default for PressMap<T> {
    fn default() -> Self { Self::new() }
}

impl<T> PressMap<T> {
    pub const fn new() -> Self { Self { entries: Vec::new() } }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn insert(&mut self, press: PressId, value: T) -> Option<T> {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(id, _)| *id == press) {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.push((press, value));
        None
    }
    pub fn get(&self, press: PressId) -> Option<&T> {
        self.entries.iter().find_map(|(id, v)| (*id == press).then_some(v))
    }
    pub fn get_mut(&mut self, press: PressId) -> Option<&mut T> {
        self.entries.iter_mut().find_map(|(id, v)| (*id == press).then_some(v))
    }
    pub fn contains(&self, press: PressId) -> bool { self.entries.iter().any(|(id, _)| *id == press) }
    pub fn take(&mut self, press: PressId) -> Option<T> {
        let idx = self.entries.iter().position(|(id, _)| *id == press)?;
        Some(self.entries.remove(idx).1)
    }
    pub fn press_for_source(&self, source: PointerSource) -> Option<PressId> {
        self.find_source(source).map(|(id, _)| id)
    }
    fn find_source(&self, source: PointerSource) -> Option<(PressId, &T)> {
        self.entries.iter().find_map(|(id, v)| id.source.matches_continuation(source).then_some((*id, v)))
    }
    pub fn held_by_other(&self, event: &PointerEvent) -> bool {
        self.entries.iter().any(|(id, _)| event.yields_to(*id))
    }
    pub fn retain_live(&mut self, event: &PointerEvent) {
        if event.press_id().is_some() {
            self.entries.retain(|(id, _)| Some(*id) == event.press_id() || event.yields_to(*id));
        }
    }
    pub fn replace(&mut self, press: PressId, value: T) {
        self.entries.clear();
        self.entries.push((press, value));
    }
    pub fn resolve(&self, event: &PointerEvent) -> Option<PressId> {
        match event.press_id() {
            Some(press) => self.contains(press).then_some(press),
            None => self.press_for_source(event.source),
        }
    }
    pub fn any_lane(&self, lane: ContactLane) -> bool { self.entries.iter().any(|(id, _)| id.lane() == lane) }
    pub fn find_lane(&self, lane: ContactLane) -> Option<(PressId, &T)> {
        self.entries.iter().find_map(|(id, v)| (id.lane() == lane).then_some((*id, v)))
    }
    pub fn take_matching(&mut self, mut pred: impl FnMut(PressId, &T) -> bool) -> Option<(PressId, T)> {
        let idx = self.entries.iter().position(|(id, v)| pred(*id, v))?;
        Some(self.entries.remove(idx))
    }
    pub fn retain(&mut self, mut keep: impl FnMut(PressId, &mut T) -> bool) {
        self.entries.retain_mut(|(id, v)| keep(*id, v));
    }
    pub fn clear(&mut self) { self.entries.clear(); }
    pub fn take_all(&mut self) -> std::vec::Drain<'_, (PressId, T)> { self.entries.drain(..) }
    pub fn iter(&self) -> impl Iterator<Item = (PressId, &T)> + Clone { self.entries.iter().map(|(id, v)| (*id, v)) }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (PressId, &mut T)> { self.entries.iter_mut().map(|(id, v)| (*id, v)) }
    pub fn values(&self) -> impl Iterator<Item = &T> + Clone { self.entries.iter().map(|(_, v)| v) }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> { self.entries.iter_mut().map(|(_, v)| v) }
    pub fn first(&self) -> Option<(PressId, &T)> { self.entries.first().map(|(id, v)| (*id, v)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
    Leave,
}

impl PointerPhase {
    pub const fn starts_contact(self) -> bool { matches!(self, Self::Down) }
    pub const fn ends_contact(self) -> bool {
        matches!(self, Self::Up | Self::Cancel | Self::Leave)
    }
}

impl From<contact_gestures::Phase> for PointerPhase {
    fn from(phase: contact_gestures::Phase) -> Self {
        use contact_gestures::Phase as P;
        match phase { P::Down => Self::Down, P::Move => Self::Move, P::Up => Self::Up, P::Cancel => Self::Cancel }
    }
}

pub const MAX_CAPTURED_PRESSES: usize = 12;

pub struct PointerEvent {
    pub source: PointerSource,
    pub phase: PointerPhase,
    pub pos: [f32; 2],
    pub viewport: [f32; 2],
    pub modifiers: KeyModifiers,
    press_grant: Cell<Option<PressGrant>>,
    press_id: Option<PressId>,
    presses: [Option<NonZeroU64>; MAX_CAPTURED_PRESSES],
    live_adjustment: bool,
    concurrent_overlap: bool,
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
    second_tap: Option<contact_gestures::SecondTap>,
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
            press_id: None,
            presses: [None; MAX_CAPTURED_PRESSES],
            live_adjustment: false,
            concurrent_overlap: false,
            device_ns: now_ns, gesture: None,
            now_ns, policy: contact_gestures::Policy::logical(1.),
            double_click: DoubleClickPolicy { interval_ns: DEFAULT_DOUBLE_CLICK_NS, distance: DEFAULT_DOUBLE_CLICK_DIST },
            display_density: crate::DisplayDensity::DEFAULT,
            window_leave: false, palm: PalmTouch::NONE, activation: None, container: None, click_count: 0, double_click_origins: None, double_click_key: None, second_tap: None,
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
    pub const fn waits_for_slop(&self) -> bool { matches!(self.phase, PointerPhase::Down) && self.source.is_touch() && self.palm.wait_for_slop }
    pub const fn is_palm_rollback(&self) -> bool { matches!(self.phase, PointerPhase::Cancel) && self.palm.rollback }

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

    pub(crate) const fn with_presses(mut self, presses: [Option<NonZeroU64>; MAX_CAPTURED_PRESSES]) -> Self {
        self.presses = presses;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_held(self, holder: PressId) -> Self {
        let mut presses = [None; MAX_CAPTURED_PRESSES];
        presses[0] = Some(holder.serial);
        self.with_presses(presses)
    }

    pub fn yields_to(&self, holder: impl Into<Option<PressId>>) -> bool {
        holder.into().is_some_and(|holder| self.press_id != Some(holder) && self.presses.contains(&Some(holder.serial)))
    }

    pub fn belongs_to(&self, holder: impl Into<Option<PressId>>) -> bool {
        holder.into().is_some_and(|holder| match self.press_id {
            Some(press) => press == holder,
            None => holder.source.matches_continuation(self.source),
        })
    }

    pub const fn lifts_contact(&self) -> bool {
        matches!(self.phase, PointerPhase::Up)
    }

    pub const fn press_id(&self) -> Option<PressId> {
        self.press_id
    }

    pub fn press_or_alloc(&self) -> PressId {
        self.press_id.unwrap_or_else(|| PressId::alloc(self.source))
    }

    pub const fn with_press_id(mut self, press_id: Option<PressId>) -> Self {
        self.press_id = press_id;
        self
    }

    pub const fn with_live_adjustment(mut self, live: bool) -> Self { self.live_adjustment = live; self }
    pub const fn is_live_adjustment(&self) -> bool { self.live_adjustment }
    pub const fn with_concurrent_overlap(mut self, overlap: bool) -> Self { self.concurrent_overlap = overlap; self }
    pub fn has_other_live_press(&self) -> bool {
        let own = self.press_id.map(|p| p.serial);
        self.concurrent_overlap || self.presses.iter().flatten().any(|&s| Some(s) != own)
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

    pub const fn second_tap(&self) -> Option<contact_gestures::SecondTap> { self.second_tap }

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

    pub(crate) fn with_second_tap(mut self, second_tap: Option<contact_gestures::SecondTap>) -> Self {
        self.second_tap = second_tap;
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
            press_id: self.press_id,
            presses: self.presses,
            live_adjustment: self.live_adjustment,
            concurrent_overlap: self.concurrent_overlap,
            now_ns: self.now_ns, device_ns: self.device_ns, gesture: self.gesture,
            policy: self.policy, double_click: self.double_click, display_density: self.display_density, window_leave: false, palm: self.palm,
            activation: None, container: None, click_count: 0, double_click_origins: None, double_click_key: None, second_tap: None,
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
    pub axis: Option<contact_gestures::Axis>,
    pub key: Option<u64>,
}

impl TapBinding {
    pub const CONTROL: Self = Self { role: TapRole::Control, mode: MultiTap::Target, axis: None, key: None };
    pub const TEXT: Self = Self { role: TapRole::Text, mode: MultiTap::Target, axis: None, key: None };
    pub const TITLE: Self = Self { role: TapRole::Title, mode: MultiTap::Target, axis: None, key: None };

    pub const fn keyed(mut self, key: u64) -> Self {
        self.key = Some(key);
        self
    }

    pub const fn within(mut self, finger: f32, precise: f32) -> Self {
        self.mode = MultiTap::Within { finger, precise };
        self
    }

    pub const fn along(mut self, axis: contact_gestures::Axis) -> Self {
        self.axis = Some(axis);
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
        contact_gestures::TapSpec { clock, min_gap_ns, max_gap_ns, max_hold_ns: policy.hold_ns(), distance, inclusive_distance: false, axis: self.axis, slop, max_count }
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

    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.pending.as_mut().map(|p| &mut p.value)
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

pub fn press_hold_update<I>(
    event: &PointerEvent,
    on_down: impl FnOnce() -> Update<I>,
    on_end: impl FnOnce() -> Update<I>,
) -> Update<I> {
    match event.phase {
        PointerPhase::Down => on_down(),
        PointerPhase::Move => Update::consumed(),
        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => on_end().with_release(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureCursorPolicy { PressedTarget, UnderPointer, Fixed(CursorIcon) }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CaptureTransition {
    #[default]
    Unchanged,
    Started(PointerSource, CaptureCursorPolicy),
    Released(PointerSource),
    Cancelled(PointerSource),
    Many(Vec<CaptureTransition>),
}

impl CaptureTransition {
    pub fn merge(&mut self, next: Self) {
        if matches!(next, Self::Unchanged) { return; }
        if matches!(self, Self::Unchanged) { *self = next; return; }
        if !matches!(self, Self::Many(_)) {
            let first = std::mem::take(self);
            *self = Self::Many(vec![first]);
        }
        let Self::Many(items) = self else { unreachable!() };
        match next {
            Self::Many(more) => items.extend(more),
            other => items.push(other),
        }
    }
    pub fn started_under_pointer(&self) -> bool {
        match self {
            Self::Started(_, CaptureCursorPolicy::UnderPointer) => true,
            Self::Many(items) => items.iter().any(Self::started_under_pointer),
            _ => false,
        }
    }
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

    pub const fn from_tap_device(device: contact_gestures::TapDevice) -> Self {
        match device {
            contact_gestures::TapDevice::Mouse => Self::Mouse,
            contact_gestures::TapDevice::Pen => Self::Pen,
            contact_gestures::TapDevice::Touch => Self::Touch,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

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
    pub controls_ignored: bool,
    pub rollback: bool,
    pub wait_for_slop: bool,
    pub paired_control: bool,
}

impl PalmTouch {
    pub const NONE: Self = Self { controls_ignored: false, rollback: false, wait_for_slop: false, paired_control: false };
    pub const ROLLBACK: Self = Self { controls_ignored: false, rollback: true, wait_for_slop: false, paired_control: false };
    pub const WAIT_FOR_SLOP: Self = Self { controls_ignored: false, rollback: false, wait_for_slop: true, paired_control: false };
    pub const PAIRED_CONTROL: Self = Self { controls_ignored: false, rollback: false, wait_for_slop: false, paired_control: true };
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PenHandoffSource {
    pub device_id: u64,
    pub contact: u64,
    pub tool_kind: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PenHandHandoff {
    Pending { source: PenHandoffSource, hand: DrawingHand, up_ns: u64 },
    Active { source: PenHandoffSource, hand: DrawingHand },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PenPose { pos: [f32; 2], auto_hand: Option<DrawingHand> }

fn auto_hand_from_tilt([tx, ty]: [f32; 2]) -> Option<DrawingHand> {
    (tx.is_finite() && ty.is_finite() && tx.abs() > PEN_TILT_HAND_THRESHOLD_RAD)
        .then_some(if tx > 0.0 { DrawingHand::Right } else { DrawingHand::Left })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContactArbiter {
    policy: PalmPolicy,
    pen_seen: bool,
    pen_hovering: bool,
    pen_handoff: Option<PenHandHandoff>,
    pen_contacts: Vec<(u64, Option<DrawingHand>)>,
    active_touches: Vec<u64>,
    suppressed_touches: Vec<u64>,
    anchors: Vec<u64>,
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

    fn palm_zone_live(&self) -> bool { self.pen_active() || self.pen_hovering || !self.anchors.is_empty() }

    pub fn in_palm_zone(&self, pos: [f32; 2], geometry: PalmGeometry) -> bool {
        let Some(pen) = self.last_pen else { return false };
        self.in_palm_zone_at(pen, pos, geometry)
    }

    pub fn in_palm_zone_for_down(&self, pen_pos: [f32; 2], pen_tilt: Option<[f32; 2]>, touch_pos: [f32; 2], geometry: PalmGeometry) -> bool {
        self.in_palm_zone_at(PenPose { pos: pen_pos, auto_hand: pen_tilt.and_then(auto_hand_from_tilt) }, touch_pos, geometry)
    }

    fn in_palm_zone_at(&self, pen: PenPose, pos: [f32; 2], geometry: PalmGeometry) -> bool {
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

    fn record_pen_pose(&mut self, pos: [f32; 2], auto_hand: Option<DrawingHand>) {
        self.last_pen = Some(PenPose { pos, auto_hand });
    }

    fn anchor_touch(&mut self, id: u64) {
        self.suppress_touch(id);
        if !self.anchors.contains(&id) { self.anchors.push(id); }
    }

    fn classify_active_touches(&mut self, cancel_outside: bool, geometry: PalmGeometry, touches: &[(u64, [f32; 2])], spare: impl Fn(u64) -> bool, keep_view: impl Fn(u64) -> bool) -> Vec<(u64, PenTouchAction)> {
        let mut actions = Vec::with_capacity(touches.len());
        for &(id, pos) in touches {
            if !keep_view(id) && self.in_palm_zone(pos, geometry) {
                self.anchor_touch(id);
                actions.push((id, PenTouchAction::Cancel));
            } else if cancel_outside && !spare(id) {
                self.suppress_touch(id);
                actions.push((id, PenTouchAction::CancelKeepView));
            } else {
                actions.push((id, PenTouchAction::Continue));
            }
        }
        actions
    }

    pub fn clear_pen_handoff(&mut self) { self.pen_handoff = None; }

    pub fn observe_pen_hover(
        &mut self,
        source: Option<(PenHandoffSource, u64)>,
        pos: [f32; 2],
        tilt: Option<[f32; 2]>,
        geometry: PalmGeometry,
        touches: &[(u64, [f32; 2])],
    ) -> Vec<(u64, PenTouchAction)> {
        let entry = !self.pen_hovering && !self.pen_active();
        self.pen_seen = true;
        let clear = tilt.and_then(auto_hand_from_tilt);
        if self.pen_active() {
            self.pen_handoff = None;
            self.record_pen_pose(pos, clear);
            return Vec::new();
        }
        let matched = match (self.pen_hovering, self.pen_handoff, source) {
            (false, Some(PenHandHandoff::Pending { source: s, hand, up_ns }), Some((src, t))) if s == src && up_ns == t => Some((s, hand)),
            (true, Some(PenHandHandoff::Active { source: s, hand }), Some((src, _))) if s == src => Some((s, hand)),
            _ => None,
        };
        let carried = if let Some((source, hand)) = matched {
            let resolved = clear.unwrap_or(hand);
            self.pen_handoff = Some(PenHandHandoff::Active { source, hand: resolved });
            Some(resolved)
        } else {
            self.pen_handoff = None;
            clear
        };
        self.pen_hovering = true;
        self.record_pen_pose(pos, carried);
        if entry { self.classify_active_touches(false, geometry, touches, |_| false, |_| false) } else { Vec::new() }
    }

    pub fn on_pen_down(&mut self, tool_id: u64, pos: [f32; 2], tilt: Option<[f32; 2]>, geometry: PalmGeometry, touches: &[(u64, [f32; 2])]) -> Vec<(u64, PenTouchAction)> {
        self.on_pen_down_with(tool_id, pos, tilt, geometry, touches, |_| false, |_| false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_pen_down_with(&mut self, tool_id: u64, pos: [f32; 2], tilt: Option<[f32; 2]>, geometry: PalmGeometry, touches: &[(u64, [f32; 2])], spare: impl Fn(u64) -> bool, keep_view: impl Fn(u64) -> bool) -> Vec<(u64, PenTouchAction)> {
        self.on_pen_event(tool_id, PointerPhase::Down, Some(pos), tilt, None);
        let allow_spare = !self.controls_ignored();
        let actions = self.classify_active_touches(true, geometry, touches, |id| allow_spare && spare(id), keep_view);
        for &(id, act) in &actions {
            if act == PenTouchAction::Continue && let Some(i) = self.suppressed_touches.iter().position(|&k| k == id) {
                self.suppressed_touches.swap_remove(i);
                if !self.active_touches.contains(&id) { self.active_touches.push(id); }
            }
        }
        actions
    }

    pub fn end_pen_hover(&mut self) { self.pen_hovering = false; self.pen_handoff = None; }

    pub fn on_pen_event(&mut self, tool_id: u64, phase: PointerPhase, pos: Option<[f32; 2]>, tilt: Option<[f32; 2]>, handoff: Option<(PenHandoffSource, u64)>) -> bool {
        let existing = self.pen_contacts.iter().position(|(id, _)| *id == tool_id);
        let saved = existing.and_then(|i| self.pen_contacts[i].1);
        let was_active = existing.is_some() || self.pen_hovering;
        let real_use = pos.is_some() || !matches!(phase, PointerPhase::Cancel | PointerPhase::Leave) || was_active;
        if real_use { self.pen_seen = true; }
        let clear = tilt.and_then(auto_hand_from_tilt);
        let fallback = match phase {
            PointerPhase::Down => None,
            PointerPhase::Move => saved,
            _ => if existing.is_some() { saved } else { self.last_pen.and_then(|pen| pen.auto_hand) },
        };
        let auto_hand = clear.or(fallback);
        if let Some(pos) = pos { self.record_pen_pose(pos, auto_hand); }
        self.pen_handoff = None;
        match phase {
            PointerPhase::Down => {
                self.pen_hovering = false;
                if let Some(i) = existing { self.pen_contacts[i].1 = auto_hand; } else { self.pen_contacts.push((tool_id, auto_hand)); }
                for id in self.active_touches.drain(..) {
                    if !self.suppressed_touches.contains(&id) { self.suppressed_touches.push(id); }
                }
                return true;
            }
            PointerPhase::Move => if let Some(i) = existing { self.pen_contacts[i].1 = auto_hand; } else { self.pen_contacts.push((tool_id, auto_hand)); }
            PointerPhase::Up => if let Some(i) = existing {
                if pos.is_some() && let Some((source, up_ns)) = handoff && let Some(hand) = clear.or(saved) {
                    self.pen_handoff = Some(PenHandHandoff::Pending { source, hand, up_ns });
                }
                self.pen_contacts.remove(i);
            }
            PointerPhase::Cancel | PointerPhase::Leave => { if let Some(i) = existing { self.pen_contacts.remove(i); } self.pen_hovering = false; }
        }
        false
    }

    pub fn suppress_touch(&mut self, id: u64) {
        self.active_touches.retain(|&known| known != id);
        if !self.suppressed_touches.contains(&id) { self.suppressed_touches.push(id); }
    }

    pub fn admit_touch(&mut self, id: u64, phase: PointerPhase, pos: Option<[f32; 2]>, geometry: PalmGeometry, risk: TouchRisk) -> TouchDecision {
        self.admit_touch_with(id, phase, pos, geometry, risk, false)
    }

    pub fn admit_touch_with(&mut self, id: u64, phase: PointerPhase, pos: Option<[f32; 2]>, geometry: PalmGeometry, risk: TouchRisk, allow_with_pen: bool) -> TouchDecision {
        if self.suppressed_touches.contains(&id) {
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave) {
                self.suppressed_touches.retain(|known| *known != id);
                self.anchors.retain(|known| *known != id);
            }
            return TouchDecision::Suppress;
        }
        match phase {
            PointerPhase::Down => {
                if self.palm_zone_live() && pos.is_some_and(|p| self.in_palm_zone(p, geometry)) {
                    self.anchor_touch(id);
                    return TouchDecision::Suppress;
                }
                if (self.pen_active() && !allow_with_pen) || self.controls_ignored() && risk != TouchRisk::AlwaysAllowFinger {
                    self.suppress_touch(id);
                    return TouchDecision::Suppress;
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

    pub fn reset_touches(&mut self) {
        self.active_touches.clear();
        self.suppressed_touches.clear();
        self.anchors.clear();
    }

    pub fn end_live_pens(&mut self) {
        self.pen_contacts.clear();
        self.pen_hovering = false;
        self.pen_handoff = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActiveCapture<K> {
    owner: K,
    current: [f32; 2],
    viewport: [f32; 2],
    modifiers: KeyModifiers,
    deferred_touch_press: bool,
    exclusive_touch: bool,
    live_adjustment: bool,
}

impl<K> ActiveCapture<K> {
    pub(crate) fn cancel_event_at(&self, press: PressId, device_ns: u64, now_ns: u64, window_leave: bool) -> PointerEvent {
        PointerEvent::from_source(
            press.source,
            PointerPhase::Cancel,
            self.current,
            self.viewport,
            now_ns,
        )
        .with_press_id(Some(press))
        .with_device_ns(device_ns)
        .with_window_leave(window_leave)
        .with_modifiers(self.modifiers)
    }

    pub(crate) fn cancel_event(&self, press: PressId, now_ns: u64) -> PointerEvent {
        self.cancel_event_at(press, now_ns, now_ns, false)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct InputDispatcher<K> {
    captures: PressMap<ActiveCapture<K>>,
}

impl<K> Default for InputDispatcher<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> InputDispatcher<K> {
    pub(crate) fn new() -> Self { Self { captures: PressMap::new() } }
    pub(crate) fn has_capture(&self) -> bool { !self.captures.is_empty() }
    pub(crate) fn has_press_capture(&self, press: PressId) -> bool { self.captures.contains(press) }
    pub(crate) fn has_lane_capture(&self, lane: ContactLane) -> bool { self.captures.any_lane(lane) }
    pub(crate) fn press_for_source(&self, source: PointerSource) -> Option<PressId> { self.captures.press_for_source(source) }
    pub(crate) fn is_full_for(&self, source: PointerSource) -> bool { self.captures.len() >= MAX_CAPTURED_PRESSES && self.captures.press_for_source(source).is_none() }
    pub(crate) fn has_other_live_adjustment(&self, source: PointerSource) -> bool { self.captures.iter().any(|(p, c)| c.live_adjustment && !p.source.matches_continuation(source)) }
    pub(crate) fn allows_concurrent_touch(&self, source: PointerSource) -> bool {
        source.is_touch() && self.captures.iter().all(|(p, c)| p.lane() != ContactLane::Touch || p.source.matches_continuation(source) || c.live_adjustment)
    }
    pub(crate) fn live_adjustment_presses(&self) -> impl Iterator<Item = PressId> + '_ { self.captures.iter().filter_map(|(p, c)| c.live_adjustment.then_some(p)) }
    pub(crate) fn lane_cancel_events(&self, lane: ContactLane, now_ns: u64) -> Vec<(PressId, PointerEvent)> {
        self.captures.iter().filter(|(p, _)| p.lane() == lane).map(|(p, c)| (p, c.cancel_event(p, now_ns))).collect()
    }
    pub(crate) fn presses(&self) -> [Option<NonZeroU64>; MAX_CAPTURED_PRESSES] {
        let mut out = [None; MAX_CAPTURED_PRESSES];
        debug_assert!(self.captures.len() <= MAX_CAPTURED_PRESSES);
        for (slot, (press, _)) in out.iter_mut().zip(self.captures.iter()) {
            *slot = Some(press.serial);
        }
        out
    }
    pub(crate) fn has_pointer_lane_capture(&self) -> bool {
        self.captures.any_lane(ContactLane::Mouse) || self.captures.any_lane(ContactLane::Pen)
    }
    pub(crate) fn has_exclusive_touch_capture(&self) -> bool {
        self.captures.iter().any(|(p, c)| p.lane() == ContactLane::Touch && c.exclusive_touch)
    }
    pub(crate) fn matches_capture_in(&self, lane: ContactLane, source: PointerSource) -> bool {
        self.captures.iter().any(|(p, _)| p.lane() == lane && p.source.matches_continuation(source))
    }
    pub(crate) fn mark_press_exclusive_touch(&mut self, press: PressId) {
        if let Some(cap) = self.captures.get_mut(press) { cap.exclusive_touch = true; }
    }
    pub(crate) fn shows_press(&self, press: PressId) -> bool { self.captures.get(press).is_none_or(|c| !c.deferred_touch_press) }
    pub fn captured_owner(&self) -> Option<K> where K: Clone {
        ContactLane::PRIORITY.into_iter().find_map(|lane| self.captures.find_lane(lane).map(|(_, c)| c.owner.clone()))
    }
    pub fn captured_primary_owner(&self) -> Option<K> where K: Clone {
        ContactLane::PRIORITY.into_iter().find_map(|lane| {
            self.captures.iter().find(|(p, _)| p.lane() == lane && !p.source.is_secondary()).map(|(_, c)| c.owner.clone())
        })
    }
    pub(crate) fn captured_owner_of(&self, press: PressId) -> Option<K> where K: Clone { self.captures.get(press).map(|c| c.owner.clone()) }
    pub(crate) fn captured_owner_in(&self, lane: ContactLane) -> Option<K> where K: Clone { self.captures.find_lane(lane).map(|(_, c)| c.owner.clone()) }
    pub(crate) fn captured_owners(&self) -> impl Iterator<Item = &K> { self.captures.values().map(|c| &c.owner) }
    pub(crate) fn captured_presses(&self) -> impl Iterator<Item = (PressId, &K)> { self.captures.iter().map(|(p, c)| (p, &c.owner)) }
    pub(crate) fn clear_capture_if(&mut self, mut pred: impl FnMut(&K) -> bool) -> bool {
        let before = self.captures.len();
        self.captures.retain(|_, cap| !pred(&cap.owner));
        self.captures.len() != before
    }

    fn install_capture(
        &mut self,
        press: PressId,
        owner: K,
        event: &PointerEvent,
        deferred_touch_press: bool,
        cursor: CaptureCursorPolicy,
    ) -> CaptureTransition {
        if !self.captures.contains(press) && self.captures.len() >= MAX_CAPTURED_PRESSES {
            return CaptureTransition::Unchanged;
        }
        self.captures.insert(press, ActiveCapture {
            owner,
            current: event.pos,
            viewport: event.viewport,
            modifiers: event.modifiers,
            deferred_touch_press,
            exclusive_touch: false,
            live_adjustment: event.is_live_adjustment(),
        });
        CaptureTransition::Started(press.source, cursor)
    }

    pub(crate) fn start_capture(&mut self, press: PressId, owner: K, event: &PointerEvent) -> CaptureTransition {
        self.install_capture(press, owner, event, event.source.is_touch(), CaptureCursorPolicy::PressedTarget)
    }

    pub(crate) fn update_capture(&mut self, press: PressId, event: &PointerEvent) {
        if let Some(cap) = self.captures.get_mut(press) {
            cap.current = event.pos;
            cap.viewport = event.viewport;
            cap.modifiers = event.modifiers;
        }
    }

    pub(crate) fn release_capture(&mut self, press: PressId, cancelled: bool) -> CaptureTransition {
        match self.captures.take(press) {
            Some(_) if cancelled => CaptureTransition::Cancelled(press.source),
            Some(_) => CaptureTransition::Released(press.source),
            None => CaptureTransition::Unchanged,
        }
    }

    pub(crate) fn cancel_press_with<I>(
        &mut self,
        press: PressId,
        device_ns: u64,
        now_ns: u64,
        window_leave: bool,
        cancel_fn: impl FnOnce(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        let Some(cap) = self.captures.take(press) else {
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        let ev = cap.cancel_event_at(press, device_ns, now_ns, window_leave);
        (cancel_fn(cap.owner, &ev), CaptureTransition::Cancelled(press.source))
    }

    #[cfg(test)]
    pub(crate) fn cancel_lane<I>(
        &mut self,
        lane: ContactLane,
        now_ns: u64,
        mut cancel_fn: impl FnMut(K, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where
        K: Clone,
    {
        let presses: Vec<PressId> = self.captures.iter().filter(|(p, _)| p.lane() == lane).map(|(p, _)| p).collect();
        let mut combined = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        for press in presses {
            let (upd, tr) = self.cancel_press_with(press, now_ns, now_ns, false, |owner, ev| cancel_fn(owner, ev));
            combined.merge(upd);
            transition.merge(tr);
        }
        (combined, transition)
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
            transition.merge(tr);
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
        allow_secondary: bool,
        mut route_fn: impl FnMut(K, PressId, &PointerEvent) -> Update<I>,
    ) -> (Update<I>, CaptureTransition)
    where K: Clone {
        let lane = ContactLane::of(event.source);
        let allow_concurrent_touch = event.is_live_adjustment() && self.allows_concurrent_touch(event.source);
        let press = match event.phase {
            PointerPhase::Down => {
                if self.is_full_for(event.source)
                    || matches!(event.source, PointerSource::Mouse { button: MouseButton::Other })
                    || (event.source.is_secondary() && (!allow_secondary || self.captures.any_lane(lane)))
                    || (event.source.is_touch() && !allow_concurrent_touch && self.captures.any_lane(ContactLane::Touch))
                {
                    return (Update::ignored(), CaptureTransition::Unchanged);
                }
                event.press_or_alloc()
            }
            _ => match self.captures.resolve(event) {
                Some(press) => press,
                None => return (Update::ignored(), CaptureTransition::Unchanged),
            },
        };
        let stamped = (event.press_id() != Some(press))
            .then(|| event.with_phase(event.phase).with_press_id(Some(press)));
        let delivered = stamped.as_ref().unwrap_or(event);
        match event.phase {
            PointerPhase::Down => {
                let mut combined = Update::ignored();
                let mut transition = CaptureTransition::Unchanged;
                if let Some((stale_press, stale)) = self.captures.take_matching(|p, _| {
                    if allow_concurrent_touch { p.source.matches_continuation(event.source) } else { p.lane() == lane }
                }) {
                    let cancel_ev = stale.cancel_event(stale_press, event.now_ns);
                    transition.merge(CaptureTransition::Cancelled(stale_press.source));
                    combined.merge(route_fn(stale.owner, stale_press, &cancel_ev));
                }
                let Some(owner) = hit_owner else {
                    return (combined, transition);
                };
                let resp = route_fn(owner.clone(), press, delivered);
                if resp.requests_capture() {
                    let cursor = match resp.capture {
                        CaptureAction::FollowPointerCursor => CaptureCursorPolicy::UnderPointer,
                        CaptureAction::FixedCursor(icon) => CaptureCursorPolicy::Fixed(icon),
                        _ => CaptureCursorPolicy::PressedTarget,
                    };
                    transition.merge(self.install_capture(
                        press,
                        owner,
                        delivered,
                        event.source.is_touch() && resp.capture == CaptureAction::Scroll,
                        cursor,
                    ));
                }
                combined.merge(resp);
                (combined, transition)
            }
            PointerPhase::Move => {
                let owner = self.captures.get(press).unwrap().owner.clone();
                self.update_capture(press, delivered);
                let resp = route_fn(owner, press, delivered);
                if resp.capture == CaptureAction::Release {
                    let tr = self.release_capture(press, false);
                    return (resp, tr);
                }
                (resp, CaptureTransition::Unchanged)
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                let owner = self.captures.get(press).unwrap().owner.clone();
                let tr = self.release_capture(press, event.phase != PointerPhase::Up);
                let resp = route_fn(owner, press, delivered);
                (resp, tr)
            }
            PointerPhase::Leave => {
                let cap = self.captures.take(press).unwrap();
                let leave_ev = PointerEvent::from_source(
                    press.source,
                    PointerPhase::Leave,
                    event.pos,
                    event.viewport,
                    event.now_ns,
                )
                .with_press_id(Some(press))
                .with_device_ns(event.device_ns)
                .with_window_leave(true)
                .with_modifiers(event.modifiers);
                (route_fn(cap.owner, press, &leave_ev), CaptureTransition::Cancelled(press.source))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_map_retains_capacity_and_stays_zero_alloc_when_idle() {
        let mut map: PressMap<u32> = PressMap::new();
        let p1 = PressId::alloc(PointerSource::Touch { id: 1 });
        let p2 = PressId::alloc(PointerSource::Touch { id: 2 });
        let ev = PointerEvent::touch(1, PointerPhase::Move, [10.0, 10.0], [200.0, 200.0], 1);

        assert!(map.is_empty());
        assert_eq!(map.len(), 0);
        assert_eq!(map.entries.capacity(), 0);
        assert_eq!(map.get(p1), None);
        assert!(!map.contains(p1));
        assert_eq!(map.press_for_source(ev.source), None);
        assert_eq!(map.resolve(&ev), None);
        assert!(!map.any_lane(ContactLane::Touch));
        assert_eq!(map.find_lane(ContactLane::Touch), None);
        assert_eq!(map.take(p1), None);
        assert_eq!(map.entries.capacity(), 0);

        assert_eq!(map.insert(p1, 10), None);
        assert_eq!(map.insert(p2, 20), None);
        let cap_after_insert = map.entries.capacity();
        assert!(cap_after_insert >= 2);
        assert_eq!(map.take(p1), Some(10));
        assert_eq!(map.entries.capacity(), cap_after_insert);
        map.clear();
        assert!(map.is_empty());
        assert_eq!(map.entries.capacity(), cap_after_insert);
        let p3 = PressId::alloc(PointerSource::Touch { id: 1 });
        assert_eq!(map.insert(p3, 30), None);
        assert_eq!(map.entries.capacity(), cap_after_insert);
    }

    #[test]
    fn twelve_captured_presses_make_thirteenth_yield_and_refuse_thirteenth_capture() {
        let vp = [800.0, 600.0];
        let mut dispatcher: InputDispatcher<u32> = InputDispatcher::new();
        let mut sources = Vec::with_capacity(MAX_CAPTURED_PRESSES);
        for id in 1..=10u64 {
            sources.push(PointerSource::Touch { id });
        }
        sources.push(PointerSource::Pen { tool_id: 1 });
        sources.push(PointerSource::Mouse { button: MouseButton::Primary });
        assert_eq!(sources.len(), MAX_CAPTURED_PRESSES);

        let mut captured = Vec::with_capacity(MAX_CAPTURED_PRESSES);
        for (i, source) in sources.into_iter().enumerate() {
            let press = PressId::alloc(source);
            let down = PointerEvent::from_source(source, PointerPhase::Down, [20.0 + i as f32, 30.0], vp, i as u64)
                .with_press_id(Some(press));
            let tr = dispatcher.start_capture(press, i as u32, &down);
            assert!(matches!(tr, CaptureTransition::Started(..)), "press {i} must capture");
            captured.push(press);
        }
        assert_eq!(dispatcher.captures.len(), MAX_CAPTURED_PRESSES);

        let thirteenth_source = PointerSource::Touch { id: 11 };
        let thirteenth_press = PressId::alloc(thirteenth_source);
        let thirteenth_down = PointerEvent::from_source(thirteenth_source, PointerPhase::Down, [200.0, 200.0], vp, 100)
            .with_press_id(Some(thirteenth_press))
            .with_presses(dispatcher.presses());
        assert_eq!(dispatcher.start_capture(thirteenth_press, 99, &thirteenth_down), CaptureTransition::Unchanged);
        assert!(!dispatcher.has_press_capture(thirteenth_press));

        let last_holder = *captured.last().unwrap();
        for &holder in &captured {
            assert!(thirteenth_down.yields_to(holder), "thirteenth press must yield to every captured holder");
        }
        let mut slot = None;
        let holder_down = PointerEvent::from_source(last_holder.source, PointerPhase::Down, [100.0, 50.0], vp, 12)
            .with_press_id(Some(last_holder));
        assert_eq!(crate::DirectDrag::track_slot(&mut slot, || Some(((), [100.0, 50.0])), &holder_down, || 0), Some(crate::DirectStep::Down));
        assert_eq!(crate::DirectDrag::track_slot(&mut slot, || Some(((), [200.0, 200.0])), &thirteenth_down, || 0), None);

        assert!(matches!(dispatcher.release_capture(last_holder, false), CaptureTransition::Released(_)));
        let after_release = PointerEvent::from_source(thirteenth_source, PointerPhase::Down, [200.0, 200.0], vp, 101)
            .with_press_id(Some(thirteenth_press))
            .with_presses(dispatcher.presses());
        assert!(!after_release.yields_to(last_holder));
        assert!(matches!(dispatcher.start_capture(thirteenth_press, 99, &after_release), CaptureTransition::Started(..)));
        assert_eq!(crate::DirectDrag::track_slot(&mut slot, || Some(((), [200.0, 200.0])), &after_release, || 0), Some(crate::DirectStep::Down));
    }
}
