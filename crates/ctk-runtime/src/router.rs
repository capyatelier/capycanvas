use crate::lifecycle::{Lifecycle, PlatformEvent};
use crate::state::PopupGesture;
use crate::services::{DropInput, DropPhase};
use crate::state::{
    CompMsg, CompSender, GesturePhase, PinnedPresentation, PointerHoverSample, PopupSlot,
    PresentedHitSnapshot, RuntimeCore, ShellLayout, ShellUiMsg, ShellUiSender,
};
use ctk::{
    ContactArbiter, ImeEvent, KeyModifiers, MouseButton, OutputScale, PalmGeometry, PalmPolicy, PalmTouch, Point,
    PointerPhase, PointerSource, PressGrant, TouchDecision, TouchRisk, WindowLogical,
};
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const PEN_LEAVE_BUTTON_GRACE_NS: u64 = 50_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputTimestamp {
    pub event_ns: u64,
    pub receipt_ns: u64,
}

impl InputTimestamp {
    pub const fn new(event_ns: u64, receipt_ns: u64) -> Self {
        Self { event_ns, receipt_ns }
    }

    pub const fn same(ns: u64) -> Self {
        Self {
            event_ns: ns,
            receipt_ns: ns,
        }
    }
}

pub use content_input::{BatchKind, BatchMeta, ContactNormalizer, ContentBatch, InputDevice, PenPhase, Sample, ValidatedSample};

#[derive(Debug, PartialEq)]
pub struct ContactInput {
    pub batch: ContentBatch,
    pub scale: f32,
    pub modifiers: KeyModifiers,
    pub press_grant: Option<PressGrant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollSource { Wheel, Touchpad, Unknown }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollDelta { Value120([i32; 2]), Pixels([f32; 2]) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPhase { Update, End, Unknown, Momentum, MomentumEnd, Cancel }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMotion {
    pub source: ScrollSource,
    pub delta: ScrollDelta,
    pub phase: ScrollPhase,
    pub host_momentum: bool,
}

impl ScrollMotion {
    pub const UI_DETENT_PX: f32 = 48.0;

    pub const fn wheel(value120: [i32; 2]) -> Self {
        Self { source: ScrollSource::Wheel, delta: ScrollDelta::Value120(value120), phase: ScrollPhase::Update, host_momentum: false }
    }

    pub const fn pixels(source: ScrollSource, delta: [f32; 2]) -> Self {
        Self { source, delta: ScrollDelta::Pixels(delta), phase: ScrollPhase::Unknown, host_momentum: false }
    }

    pub fn ui_delta_logical(self, page_height: Option<f32>) -> [f32; 2] {
        match self.delta {
            ScrollDelta::Value120([x, y]) => {
                let step = page_height.filter(|page| *page > 0.0).map_or(Self::UI_DETENT_PX, |page| page.powf(2.0 / 3.0));
                [x as f32 / 120.0 * Self::UI_DETENT_PX, y as f32 / 120.0 * step]
            }
            ScrollDelta::Pixels(delta) => delta,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ScrollStream {
    last_ns: Option<u64>,
    precise: bool,
}

impl ScrollStream {
    const NOTCH_PX: f32 = 40.0;

    fn classify(&mut self, motion: ScrollMotion, time_ns: u64) -> (ctk::ScrollGesture, bool) {
        let fresh = self.last_ns.replace(time_ns).is_none_or(|last| time_ns.saturating_sub(last) > ctk::SCROLL_GESTURE_GAP_NS);
        self.precise = match (motion.source, motion.delta) {
            (ScrollSource::Wheel, _) => false,
            (ScrollSource::Touchpad, _) => true,
            (ScrollSource::Unknown, ScrollDelta::Pixels([x, y])) if fresh => x.abs().max(y.abs()) < Self::NOTCH_PX,
            (ScrollSource::Unknown, _) => self.precise,
        };
        let glide = if motion.host_momentum { ctk::GlideSource::Platform } else { ctk::GlideSource::App };
        let gesture = match (self.precise, motion.phase) {
            (false, _) => ctk::ScrollGesture::Detent,
            (true, ScrollPhase::Update) => ctk::ScrollGesture::Held,
            (true, ScrollPhase::Unknown) => ctk::ScrollGesture::Stream(glide),
            (true, ScrollPhase::Momentum) => ctk::ScrollGesture::Momentum,
            (true, ScrollPhase::End) => ctk::ScrollGesture::Lift(glide),
            (true, ScrollPhase::MomentumEnd | ScrollPhase::Cancel) => ctk::ScrollGesture::End,
        };
        (gesture, fresh)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContentScroll {
    pub position_physical: [f32; 2],
    pub delta: ScrollDelta,
    pub gesture: ctk::ScrollGesture,
    pub modifiers: KeyModifiers,
    pub time_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseKind {
    Request,
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum RoutedContentEvent {
    Pointer {
        id: u64,
        phase: PointerPhase,
        button: MouseButton,
        position_physical: [f32; 2],
        time: InputTimestamp,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    PointerHover(Option<([f32; 2], u64)>),
    Touch(Vec<ContentTouch>),
    Pinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
        time_ns: u64,
        explicit_end: bool,
    },
    TrackpadTouch {
        id: u64,
        phase: PointerPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    Scroll(ContentScroll),
    StopScroll,
    Contact {
        batch: ContentBatch,
        route: ContactRoute,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    PenSurfaceContact { batch: ContentBatch },
    PencilSettings(content_input::PencilSettings),
    PencilGesture {
        gesture: content_input::PencilGesture,
        position_logical: Option<[f32; 2]>,
    },
    Blur,
    EndHeldPens,
    ContentGeometry { layout: Arc<crate::state::ShellLayout> },
    RequestClose(CloseKind),
}

pub trait ContentEventSink: ctk_loop::MaybeSend + ctk_loop::MaybeSync + 'static {
    fn on_content_event(&self, event: RoutedContentEvent);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PendingDismissal { popups: Arc<[ctk_scene::SurfaceId]>, surfaces: Arc<[ctk_scene::SurfaceId]> }

impl PendingDismissal {
    fn is_empty(&self) -> bool { self.popups.is_empty() && self.surfaces.is_empty() }
    fn with_popups(mut self, ids: Arc<[ctk_scene::SurfaceId]>) -> Self { self.popups = ctk_scene::merge_surface_ids(&self.popups, &ids); self }
    fn with_surfaces(mut self, ids: Arc<[ctk_scene::SurfaceId]>) -> Self { self.surfaces = ctk_scene::merge_surface_ids(&self.surfaces, &ids); self }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureTarget {
    Ui,
    ExclusiveUi,
    Content,
    ContentNav,
    EdgeBack,
    PendingEdge,
    PendingDismiss,
    Menu { generation: u64, rows_id: u64, row: Option<usize> },
    PopupDismissal,
    Suppressed,
    Swallowed,
}

#[derive(Default)]
struct SecondTap {
    interface_press: Option<(PointerSource, [f32; 2], u64)>,
    contact: Option<PointerSource>,
    slop_physical: f32,
    down: Option<([f32; 2], u64)>,
    held: Vec<RouterAction>,
}

impl SecondTap {
    const HOLD_NS: u64 = ctk::GesturePolicy::logical(1.0).hold_ns();

    fn note_press(&mut self, source: PointerSource, pos: [f32; 2], time_ns: u64, route: &PressRoute, layout: &ShellLayout) {
        let on_interface = matches!(route, PressRoute::Ui { .. } | PressRoute::Menu { .. } | PressRoute::Dismiss { on_interface: true, .. });
        let first = std::mem::replace(&mut self.interface_press, on_interface.then_some((source, pos, time_ns)));
        if !self.held.is_empty() { return; }
        let slop = ctk::GesturePolicy::logical(1.0).slop;
        let (slop, distance) = match source {
            PointerSource::Mouse { .. } => (layout.double_click.distance, layout.double_click.distance),
            _ => (slop, 3.0 * slop),
        };
        self.slop_physical = slop * layout.scale as f32;
        self.contact = first.filter(|&(device, at, at_ns)| {
            !on_interface && std::mem::discriminant(&device) == std::mem::discriminant(&source)
                && time_ns.saturating_sub(at_ns) <= layout.double_click.interval_ns
                && (pos[0] - at[0]).hypot(pos[1] - at[1]) <= distance
        }).map(|_| source);
    }

    fn is_idle(&self) -> bool {
        self.interface_press.is_none() && self.contact.is_none()
    }

    fn deadline_ns(&self) -> Option<u64> {
        self.down.map(|(_, down_ns)| down_ns.saturating_add(Self::HOLD_NS))
    }

    fn drop_tap(&mut self) {
        self.contact = None;
        self.down = None;
        self.held.clear();
    }

    fn deliver(&mut self, emit: &mut impl FnMut(RouterAction)) {
        self.contact = None;
        self.down = None;
        self.held.drain(..).for_each(emit);
    }

    fn pass(&mut self, action: RouterAction, emit: &mut impl FnMut(RouterAction)) {
        let samples: Vec<(PointerPhase, [f32; 2], u64)> = match (self.contact, &action) {
            (Some(PointerSource::Mouse { button: pressed }), &RouterAction::ContentPointer { phase, button, position_physical, time, .. }) if button == pressed => vec![(phase, position_physical, time.event_ns)],
            (Some(PointerSource::Touch { id }), RouterAction::ContentTouch(touches)) => {
                if touches.iter().any(|touch| touch.id != id) {
                    self.deliver(emit);
                    return emit(action);
                }
                touches.iter().map(|touch| (touch.phase, touch.position_physical, touch.time.event_ns)).collect()
            }
            (Some(PointerSource::Pen { tool_id }), RouterAction::ContentContact { batch, .. }) if batch.contact() == tool_id => match batch.kind() {
                BatchKind::Real => batch.samples().iter().map(|sample| (match sample.phase {
                    PenPhase::Down => PointerPhase::Down,
                    PenPhase::Move | PenPhase::Hover => PointerPhase::Move,
                    PenPhase::Up => PointerPhase::Up,
                    PenPhase::Cancel => PointerPhase::Cancel,
                }, sample.position, sample.time_ns)).collect(),
                BatchKind::Predicted if !self.held.is_empty() => return self.held.push(action),
                BatchKind::Correction if self.holds_estimate_of(batch) => return self.held.push(action),
                _ => return emit(action),
            },
            (Some(_), RouterAction::ContentEndHeldPens | RouterAction::ContentBlur) => {
                self.drop_tap();
                return emit(action);
            }
            _ => return emit(action),
        };
        if self.held.is_empty() && samples.first().is_none_or(|&(phase, ..)| phase != PointerPhase::Down) {
            self.contact = None;
            return emit(action);
        }
        for (phase, pos, time_ns) in samples {
            let (down, down_ns) = *self.down.get_or_insert((pos, time_ns));
            if matches!(phase, PointerPhase::Cancel | PointerPhase::Leave) { return self.drop_tap(); }
            if (pos[0] - down[0]).hypot(pos[1] - down[1]) > self.slop_physical || time_ns.saturating_sub(down_ns) >= Self::HOLD_NS {
                self.deliver(emit);
                return emit(action);
            }
            if phase == PointerPhase::Up { return self.drop_tap(); }
        }
        self.held.push(action);
    }

    fn holds_estimate_of(&self, correction: &ContentBatch) -> bool {
        let tokens = |batch: &ContentBatch| batch.samples().iter().filter_map(|sample| sample.estimate.map(|estimate| estimate.token)).collect::<Vec<_>>();
        let corrected = tokens(correction);
        self.held.iter().any(|action| matches!(action, RouterAction::ContentContact { batch, .. } if tokens(batch).iter().any(|token| corrected.contains(token))))
    }
}

#[derive(Clone, Debug)]
struct ContactCapture {
    origin: [f32; 2],
    pos: [f32; 2],
    target: CaptureTarget,
    adjustment: bool,
    surface: Option<ctk_scene::SurfaceId>,
    moved: bool,
    slop: f32,
    deferred: PendingDismissal,
}

impl ContactCapture {
    fn new(pos: [f32; 2], target: CaptureTarget) -> Self {
        Self { origin: pos, pos, target, adjustment: false, surface: None, moved: false, slop: 0.0, deferred: PendingDismissal::default() }
    }

    fn with_deferred(pos: [f32; 2], target: CaptureTarget, deferred: PendingDismissal) -> Self {
        Self { origin: pos, pos, target, adjustment: false, surface: None, moved: false, slop: 0.0, deferred }
    }

    fn with_adjustment(mut self, adjustment: bool, slop: f32, surface: Option<ctk_scene::SurfaceId>) -> Self {
        self.adjustment = adjustment;
        self.surface = adjustment.then_some(surface).flatten();
        self.slop = if slop > 0.0 { slop } else { ctk::GesturePolicy::logical(1.0).slop };
        self
    }
}

impl CaptureTarget {
    const fn is_ignored(self) -> bool {
        matches!(self, Self::Suppressed | Self::Swallowed)
    }

    const fn is_ui(self) -> bool {
        matches!(self, Self::Ui | Self::ExclusiveUi)
    }
}

#[derive(Clone, Debug)]
struct PendingTouchRecord {
    slot: i32,
    id: u64,
    down_pos: [f32; 2],
    down_time: InputTimestamp,
    scale: f32,
    dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    moves: Vec<([f32; 2], InputTimestamp)>,
}

impl PendingTouchRecord {
    fn new(slot: i32, id: u64, down_pos: [f32; 2], down_time: InputTimestamp, scale: f32, dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>) -> Self {
        Self { slot, id, down_pos, down_time, scale, dismiss_surfaces, moves: Vec::new() }
    }
    fn chord_eligible(&self, event_ns: u64) -> bool {
        event_ns.saturating_sub(self.down_time.event_ns) <= ctk::CHORD_NS
    }
    fn record_move(&mut self, pos: [f32; 2], time: InputTimestamp, keep_for_content: bool) {
        if keep_for_content || self.chord_eligible(time.event_ns) {
            self.moves.push((pos, time));
        } else {
            self.moves.clear();
        }
    }
}

#[derive(Debug)]
struct PendingEdgeContact {
    record: PendingTouchRecord,
    presentation: Option<PinnedPresentation>,
    candidate: ctk_scene::PresentedEdgeCandidate,
    plan: Option<ctk_scene::CanvasSurfacePlan>,
}

#[derive(Clone, Debug)]
struct PendingDismissContact {
    record: PendingTouchRecord,
    plan: ctk_scene::SurfaceDecision,
    touch_slop: f32,
}

#[derive(Clone, Copy)]
struct PressQuery { pos: [f32; 2], kind: ctk_scene::HitPointerKind, allow_dismiss: bool, primary: bool, controls_ignored: bool, other_adjustment: bool, pen_tilt: Option<[f32; 2]> }

struct PendingTouchSample {
    scale: f32,
    contact: TouchInput,
    snapshot: Option<PinnedPresentation>,
}

#[derive(Clone, Debug)]
struct EdgeBackContact {
    slot: i32,
    id: u64,
    down_pos: [f32; 2],
    down_time: InputTimestamp,
    scale: f32,
    viewport: [f32; 2],
    insets: [f32; 2],
    blocked: Vec<ctk_scene::Rect>,
    dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PenRoute {
    Content,
    Ui,
    Consumed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseButtons(pub u8);

impl MouseButtons {
    pub fn holds(self, button: MouseButton) -> bool {
        self.0 & match button {
            MouseButton::Primary => 0b1,
            MouseButton::Secondary => 0b10,
            MouseButton::Middle => 0b100,
            MouseButton::Other => 0b11000,
        } != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackGesturePhase {
    Started,
    Progress(f32),
    Committed,
    CommittedImmediate,
    Cancelled,
}

#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum RouterInput {
    Contact(ContactInput),
    ContactLeave {
        contact: u64,
        time_ns: u64,
    },
    ContactHoverExit {
        contact: u64,
        time_ns: u64,
    },
    PointerEnter {
        position_logical: [f32; 2],
        scale: f32,
        modifiers: KeyModifiers,
        time: InputTimestamp,
    },
    PointerMove {
        buttons: Option<MouseButtons>,
        position_logical: [f32; 2],
        scale: f32,
        modifiers: KeyModifiers,
        time: InputTimestamp,
    },
    PointerLeave {
        scale: f32,
        time_ns: u64,
    },
    PointerCancel {
        scale: f32,
        time: InputTimestamp,
    },
    PointerButton {
        button: MouseButton,
        pressed: bool,
        scale: f32,
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        time: InputTimestamp,
    },
    Scroll {
        position_logical: Option<[f32; 2]>,
        scale: f32,
        motion: ScrollMotion,
        modifiers: KeyModifiers,
        time_ns: u64,
    },
    Touch {
        scale: f32,
        contacts: Vec<TouchInput>,
    },
    TouchPalmCancel {
        scale: f32,
        contacts: Vec<TouchInput>,
    },
    TouchSample {
        scale: f32,
        contact: TouchInput,
    },
    TouchFrame,
    TouchCancelAll {
        scale: f32,
        time: InputTimestamp,
    },
    Pinch {
        phase: GesturePhase,
        origin_logical: Option<[f32; 2]>,
        delta_logical: [f32; 2],
        scale_factor: f32,
        gesture_scale: Option<f32>,
        rotation_radians: f32,
        time_ns: u64,
        explicit_end: bool,
    },
    TrackpadTouch {
        slot: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        scale: f32,
        time_ns: u64,
    },
    Key {
        key: ctk::KeyEvent,
        time_ns: u64,
    },
    Back {
        time_ns: u64,
    },
    BackGesture {
        phase: BackGesturePhase,
        time_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        time_ns: u64,
    },
    Drop(DropInput),
    Lifecycle {
        state: Lifecycle,
        scale: f32,
        time: InputTimestamp,
    },
    WindowFocus {
        focused: bool,
        scale: f32,
        time: InputTimestamp,
    },
    Tick {
        time_ns: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum RouterAction {
    ContentPointer {
        id: u64,
        phase: PointerPhase,
        button: MouseButton,
        position_physical: [f32; 2],
        time: InputTimestamp,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    ContentPointerHover(Option<([f32; 2], u64)>),
    ContentTouch(Vec<ContentTouch>),
    ContentPinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
        time_ns: u64,
        explicit_end: bool,
    },
    ContentTrackpadTouch {
        id: u64,
        phase: PointerPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    ContentScroll(ContentScroll),
    ContentStopScroll,
    ContentContact {
        batch: ContentBatch,
        route: ContactRoute,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    PenSurfaceContact { batch: ContentBatch },
    ContentBlur,
    ContentEndHeldPens,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactRoute { Direct, SingleGesture(u64) }

#[derive(Debug, PartialEq)]
pub struct TouchInput {
    pub slot: i32,
    pub phase: PointerPhase,
    pub position_logical: Option<[f32; 2]>,
    pub press_grant: Option<PressGrant>,
    pub time: InputTimestamp,
}

impl RouterInput {
    pub fn touch_frame(scale: f32, mut contacts: Vec<TouchInput>) -> Option<Self> {
        contacts.sort_by_key(|contact| contact.time.event_ns);
        (!contacts.is_empty()).then_some(Self::Touch { scale, contacts })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchCancelReason {
    #[default]
    Rollback,
    KeepView,
    Turn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentTouch {
    pub route: ContactRoute,
    pub id: u64,
    pub phase: PointerPhase,
    pub position_physical: [f32; 2],
    pub time: InputTimestamp,
    pub cancel_reason: TouchCancelReason,
    pub navigation_only: bool,
    pub dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
}

const MOUSE_HOVER: PointerSource = PointerSource::Mouse { button: MouseButton::Primary };

enum PressRoute {
    Ignored,
    Menu { generation: u64, rows_id: u64, row: Option<usize>, controls_ignored: bool },
    Dismiss { popups_down: Arc<[ctk_scene::SurfaceId]>, popups_up: Arc<[ctk_scene::SurfaceId]>, on_interface: bool },
    Ui {
        presentation: Arc<crate::state::PresentedHitSnapshot>,
        popup_down: Arc<[ctk_scene::SurfaceId]>,
        popup_up: Arc<[ctk_scene::SurfaceId]>,
        popup_state: ctk_scene::PopupPressState,
        exclusive: bool,
        adjustment: bool,
        surface: Option<ctk_scene::SurfaceId>,
    },
    Content {
        presentation: Arc<crate::state::PresentedHitSnapshot>,
        edge_candidate: Option<(ctk_scene::PresentedEdgeCandidate, PinnedPresentation)>,
        canvas_plan: Option<Box<ctk_scene::CanvasSurfacePlan>>,
    },
}

const ESTIMATE_ROUTE_CAPACITY: usize = 4096;

#[derive(Default)]
struct EstimateRoutes {
    routes: HashMap<(u64, u64, NonZeroU64), bool>,
    order: VecDeque<(u64, u64, NonZeroU64)>,
}

impl EstimateRoutes {
    fn record(&mut self, device_id: u64, contact: u64, token: NonZeroU64, to_content: bool) {
        let key = (device_id, contact, token);
        if let Some(existing) = self.routes.get_mut(&key) {
            *existing = to_content;
            return;
        }
        while self.routes.len() >= ESTIMATE_ROUTE_CAPACITY {
            let Some(oldest) = self.order.pop_front() else { break };
            self.routes.remove(&oldest);
        }
        self.routes.insert(key, to_content);
        self.order.push_back(key);
    }

    fn get(&self, device_id: u64, contact: u64, token: NonZeroU64) -> Option<bool> {
        self.routes.get(&(device_id, contact, token)).copied()
    }
}

#[derive(Default)]
struct ContentPair {
    contacts: Vec<(u64, [f32; 2])>,
    peak: usize,
    slop: f32,
    accum: ctk::TransformAccum,
    moved: bool,
    kept_cancel: bool,
}

impl ContentPair {
    fn observe(&mut self, id: u64, phase: PointerPhase, pos: [f32; 2], slop: f32) {
        match phase {
            PointerPhase::Down => {
                if self.contacts.is_empty() {
                    *self = Self { slop: if slop.is_finite() && slop > 0.0 { slop } else { ctk::DEFAULT_SLOP }, ..Self::default() };
                }
                if let Some(entry) = self.contacts.iter_mut().find(|(cid, _)| *cid == id) { entry.1 = pos; }
                else { self.contacts.push((id, pos)); }
                self.peak = self.peak.max(self.contacts.len());
                self.accum = ctk::TransformAccum::default();
            }
            PointerPhase::Move => {
                let Some(i) = self.contacts.iter().position(|(cid, _)| *cid == id) else { return };
                let prev = std::mem::replace(&mut self.contacts[i].1, pos);
                if self.moved || self.peak >= 3 || self.contacts.len() < 2 || i >= 2 { return; }
                let pair = [
                    (if i == 0 { prev } else { self.contacts[0].1 }, self.contacts[0].1),
                    (if i == 1 { prev } else { self.contacts[1].1 }, self.contacts[1].1),
                ];
                self.moved |= self.accum.step(pair, self.slop).is_some();
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                self.contacts.retain(|&(cid, _)| cid != id);
                self.accum = ctk::TransformAccum::default();
                if self.contacts.is_empty() { *self = Self::default(); }
                else if !self.moved && self.peak >= 2 { self.peak = self.peak.max(3); }
            }
        }
    }

    fn is_moving_pair_driver(&self, id: u64) -> bool {
        self.moved && self.contacts.len() >= 2 && self.contacts.iter().take(2).any(|&(cid, _)| cid == id)
    }

    fn keeps_view(&self, id: u64) -> bool {
        self.is_moving_pair_driver(id) || (self.kept_cancel && self.contacts.iter().any(|&(cid, _)| cid == id))
    }

    fn cancel_keeps_view(&mut self, id: u64) -> bool {
        if self.is_moving_pair_driver(id) { self.kept_cancel = true; return true; }
        self.kept_cancel && self.contacts.iter().any(|&(cid, _)| cid == id)
    }

    fn poison_palm(&mut self, id: u64) {
        self.moved = false;
        self.kept_cancel = false;
        self.peak = self.peak.max(3);
        self.observe(id, PointerPhase::Cancel, [0.0; 2], 0.0);
    }

    fn clear(&mut self) { *self = Self::default(); }
}

pub struct InputRouter {
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    pointer_logical: [f32; 2],
    pointer_capture: Option<(CaptureTarget, MouseButton)>,
    pointer_adjustment: bool,
    pointer_over_chrome: bool,
    content_hover: Option<PointerSource>,
    touch_contacts: HashMap<i32, (u64, ContactCapture)>,
    next_touch_id: u64,
    pending_touch: Vec<PendingTouchSample>,
    content_touch_candidate: Option<(u64, u64)>,
    content_pair: ContentPair,
    pen_captures: HashMap<u64, ContactCapture>,
    pen_estimate_routes: EstimateRoutes,
    pen_over_chrome: bool,
    pen_side_button: content_input::PressButton,
    pending_pen_button_leave: Option<(u64, u64)>,
    pinch_scale: Option<f32>,
    pinch_ignored: bool,
    pinch_explicit_end: bool,
    trackpad_touches: HashMap<u64, (u64, [f32; 2])>,
    trackpad_ignored: bool,
    tooltip_generation: Option<u64>,
    arbiter: ContactArbiter,
    last_synced_policy: PalmPolicy,
    scroll_stream: ScrollStream,
    canvas_scroll_active: bool,
    canvas_may_coast: bool,
    edge_back: ctk::EdgeBackTrack,
    edge_back_contact: Option<EdgeBackContact>,
    pending_edge: Option<PendingEdgeContact>,
    pending_dismiss: Option<PendingDismissContact>,
    second_tap: SecondTap,
}

impl InputRouter {
    pub fn new(
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Self {
        Self {
            shared,
            comp_tx,
            ui_tx,
            pointer_logical: [0.0, 0.0],
            pointer_capture: None,
            pointer_adjustment: false,
            pointer_over_chrome: false,
            content_hover: None,
            touch_contacts: HashMap::new(),
            next_touch_id: 1,
            pending_touch: Vec::new(),
            content_touch_candidate: None,
            content_pair: ContentPair::default(),
            pen_captures: HashMap::new(),
            pen_estimate_routes: EstimateRoutes::default(),
            pen_over_chrome: false,
            pen_side_button: content_input::PressButton::Primary,
            pending_pen_button_leave: None,
            pinch_scale: None,
            pinch_ignored: false,
            pinch_explicit_end: false,
            trackpad_touches: HashMap::new(),
            trackpad_ignored: false,
            tooltip_generation: None,
            arbiter: ContactArbiter::default(),
            last_synced_policy: PalmPolicy::default(),
            scroll_stream: ScrollStream::default(),
            canvas_scroll_active: false,
            canvas_may_coast: false,
            edge_back: ctk::EdgeBackTrack::default(),
            edge_back_contact: None,
            pending_edge: None,
            pending_dismiss: None,
            second_tap: SecondTap::default(),
        }
    }

    fn route<R>(&mut self, mut emit: impl FnMut(RouterAction), run: impl FnOnce(&mut Self, &mut dyn FnMut(RouterAction)) -> R) -> R {
        if self.second_tap.is_idle() { return run(self, &mut emit); }
        let mut actions = Vec::new();
        let result = run(self, &mut |action| actions.push(action));
        for action in actions { self.second_tap.pass(action, &mut emit); }
        result
    }

    pub fn contact_policy(&self) -> PalmPolicy {
        self.arbiter.policy()
    }

    pub fn set_contact_policy(&mut self, policy: PalmPolicy) {
        self.arbiter.set_policy(policy);
    }

    fn stop_canvas_scroll(&mut self, emit: &mut impl FnMut(RouterAction)) {
        self.canvas_scroll_active = false;
        if std::mem::take(&mut self.canvas_may_coast) { emit(RouterAction::ContentStopScroll); }
    }

    fn emit_canvas_scroll(&mut self, content: ContentScroll, emit: &mut impl FnMut(RouterAction)) {
        use ctk::{GlideSource, ScrollGesture};
        self.canvas_may_coast = !matches!(content.gesture, ScrollGesture::Detent | ScrollGesture::End);
        self.canvas_scroll_active = self.canvas_may_coast && content.gesture != ScrollGesture::Lift(GlideSource::App);
        emit(RouterAction::ContentScroll(content));
    }

    fn pending_blockers_live(&self, blockers: &[ctk_scene::SurfaceId]) -> bool {
        if blockers.is_empty() {
            return true;
        }
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        blockers.iter().all(|id| {
            sync.is_live(*id)
                && !sync.is_dismissed_blocking(*id)
                && snap.regions.surfaces().iter().any(|s| s.id == *id)
        })
    }

    fn pending_edge_is_live(&self, pending: &PendingEdgeContact) -> bool {
        let snap = self.shared.ui.presented_hits.load();
        snap.regions.edge_candidate().map(|c| c.revision) == Some(pending.candidate.revision)
            && pending.plan.as_ref().is_none_or(|p| self.pending_blockers_live(&p.touch.blocking_after_down))
    }

    fn expire_stale_pending_dismiss(&mut self, skip_slot: Option<i32>) -> bool {
        let Some(pending) = self.pending_dismiss.as_ref() else { return false };
        if self.pending_blockers_live(&pending.plan.blocking_after_down) {
            return true;
        }
        let slot = self.pending_dismiss.take().unwrap().record.slot;
        if skip_slot != Some(slot) {
            self.set_slot_target(slot, CaptureTarget::Swallowed);
        }
        false
    }

    fn pending_edge_can_reach_content(pending: &PendingEdgeContact) -> bool {
        pending.plan.as_ref().is_none_or(|p| !p.touch.blocks_canvas)
    }

    fn retire_stale_pending_edge(&mut self, pending: PendingEdgeContact) {
        let Some((_, capture)) = self.touch_contacts.get_mut(&pending.record.slot) else { return };
        if let Some(plan) = pending.plan {
            let ids = plan.touch.surface_up;
            if !ids.is_empty() || !capture.deferred.is_empty() {
                capture.target = CaptureTarget::PopupDismissal;
                capture.deferred = std::mem::take(&mut capture.deferred).with_surfaces(ids);
                return;
            }
        }
        capture.target = CaptureTarget::Swallowed;
    }

    fn prune_consuming_pending_edge(pending: &mut PendingEdgeContact, time_ns: u64) {
        if !Self::pending_edge_can_reach_content(pending)
            && time_ns.saturating_sub(pending.record.down_time.event_ns) >= pending.candidate.hold_ns
        {
            pending.presentation = None;
        }
    }

    fn pending_edge_decision(candidate: &ctk_scene::PresentedEdgeCandidate, delta: [f32; 2]) -> Option<bool> {
        ctk::edge_claim(
            delta,
            usize::from(candidate.axis != 0),
            candidate.closing_only.then_some(candidate.closing_sign),
            ctk::EDGE_GRAB_DISTANCE,
        )
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        let edge = self.pending_edge.as_ref()
            .filter(|p| Self::pending_edge_can_reach_content(p) || p.presentation.is_some())
            .map(|p| p.record.down_time.event_ns.saturating_add(p.candidate.hold_ns));
        edge.into_iter()
            .chain(self.second_tap.deadline_ns())
            .chain(self.pending_pen_button_leave.map(|(_, due_ns)| due_ns))
            .min()
    }

    fn set_slot_target(&mut self, slot: i32, next: CaptureTarget) {
        if let Some((_, capture)) = self.touch_contacts.get_mut(&slot) {
            capture.target = next;
        }
    }

    fn cancel_pending_slot(&mut self, slot: i32) {
        if self.pending_edge.as_ref().is_some_and(|p| p.record.slot == slot) {
            self.pending_edge = None;
        }
        if self.pending_dismiss.as_ref().is_some_and(|p| p.record.slot == slot) {
            self.pending_dismiss = None;
        }
    }

    fn replace_touch_contact(&mut self, slot: i32, next: (u64, ContactCapture), scale: f32, time: InputTimestamp, content: &mut Vec<ContentTouch>) {
        if let Some((old_id, ContactCapture { pos: old_pos, target: old_target, .. })) = self.touch_contacts.insert(slot, next) {
            self.retire_touch_in_arbiter(old_id, PointerPhase::Cancel, Some(old_pos));
            if !old_target.is_ignored() {
                if old_target == CaptureTarget::EdgeBack { self.cancel_edge_back(time.event_ns); }
                else if matches!(old_target, CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss) {
                    self.cancel_pending_slot(slot);
                } else {
                    self.deliver_touch(old_target, old_id, PointerPhase::Cancel, old_pos, scale, None, None, time, PalmTouch::NONE, content);
                }
            }
        }
    }

    fn sync_palm(&mut self) {
        let palm = self.shared.ui.palm();
        if palm.policy != self.last_synced_policy {
            self.last_synced_policy = palm.policy;
            self.arbiter.set_policy(palm.policy);
        }
        if palm.pen_seen { self.arbiter.set_pen_seen(true); }
    }

    fn active_touch_positions(&self) -> Vec<(u64, [f32; 2])> {
        let mut active: Vec<_> = self
            .touch_contacts
            .values()
            .filter(|(_, c)| !c.target.is_ignored())
            .map(|(id, c)| (*id, c.pos))
            .collect();
        active.sort_unstable_by_key(|&(id, _)| id);
        active
    }

    fn cancel_palm_touches(
        &mut self,
        actions: &[(u64, ctk::PenTouchAction)],
        scale: f32,
        time: InputTimestamp,
        emit: &mut (impl FnMut(RouterAction) + ?Sized),
    ) {
        let cancels: Vec<_> = actions
            .iter()
            .map(|&(id, action)| {
                let reason = match action {
                    ctk::PenTouchAction::Continue => None,
                    ctk::PenTouchAction::Cancel => Some(TouchCancelReason::Rollback),
                    ctk::PenTouchAction::CancelKeepView => Some(TouchCancelReason::KeepView),
                };
                (id, reason)
            })
            .collect();
        self.cancel_active_touches(&cancels, true, scale, time, emit);
    }

    fn cancel_active_touches(
        &mut self,
        actions: &[(u64, Option<TouchCancelReason>)],
        from_palm: bool,
        scale: f32,
        time: InputTimestamp,
        emit: &mut (impl FnMut(RouterAction) + ?Sized),
    ) {
        let mut content = Vec::new();
        for &(id, cancel_reason) in actions {
            let Some(slot) = self
                .touch_contacts
                .iter()
                .find_map(|(&slot, (cid, c))| (*cid == id && !c.target.is_ignored()).then_some(slot))
            else {
                continue;
            };
            let (pos, old_target, adjustment, moved) = {
                let (_, c) = self.touch_contacts.get(&slot).unwrap();
                (c.pos, c.target, c.adjustment, c.moved)
            };
            if matches!(old_target, CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss) {
                if let Some((_, c)) = self.touch_contacts.get_mut(&slot) {
                    c.target = CaptureTarget::Suppressed;
                    c.deferred = PendingDismissal::default();
                }
                self.arbiter.suppress_touch(id);
                self.cancel_pending_slot(slot);
                if self.content_touch_candidate.is_some_and(|(active, _)| active == id) {
                    self.content_touch_candidate = None;
                }
                continue;
            }
            let Some(cancel_reason) = cancel_reason else { continue };
            if let Some((_, c)) = self.touch_contacts.get_mut(&slot) {
                c.target = CaptureTarget::Suppressed;
                c.deferred = PendingDismissal::default();
            }
            if old_target == CaptureTarget::EdgeBack {
                self.cancel_edge_back(time.event_ns);
            } else {
                let palm = if from_palm && adjustment && (cancel_reason == TouchCancelReason::Rollback || !moved) {
                    PalmTouch::ROLLBACK
                } else {
                    PalmTouch::NONE
                };
                self.deliver_touch_with_reason(
                    old_target, id, PointerPhase::Cancel, pos, scale, None, None, time, palm, cancel_reason, &mut content,
                );
            }
            if self.content_touch_candidate.is_some_and(|(active, _)| active == id) {
                self.content_touch_candidate = None;
            }
        }
        if !content.is_empty() {
            emit(RouterAction::ContentTouch(content));
        }
    }

    fn retire_touch_in_arbiter(&mut self, id: u64, phase: PointerPhase, pos: Option<[f32; 2]>) {
        let _ = self.arbiter.admit_touch(id, phase, pos, PalmGeometry::new([0.0; 2], None), TouchRisk::Standard);
    }

    fn retire_buffered_touch_terminals(&mut self, mut pending: Vec<PendingTouchSample>, force_cancel: bool) {
        pending.sort_by_key(|sample| sample.contact.time.event_ns);
        for sample in pending {
            let phase = sample.contact.phase;
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave)
                && (force_cancel || self.touch_contacts.get(&sample.contact.slot).is_some_and(|(_, c)| c.target.is_ignored()))
                && let Some((contact_id, ContactCapture { pos: last_pos, .. })) = self.touch_contacts.remove(&sample.contact.slot)
            {
                let retire_phase = if force_cancel { PointerPhase::Cancel } else { phase };
                let retire_pos = if retire_phase == PointerPhase::Cancel {
                    last_pos
                } else {
                    sample.contact.position_logical.unwrap_or(last_pos)
                };
                self.retire_touch_in_arbiter(
                    contact_id,
                    retire_phase,
                    Some(retire_pos),
                );
            }
        }
    }

    fn hits_ready(&self, snap: Option<&Arc<PresentedHitSnapshot>>) -> bool {
        let bound = self.shared.shell.layout.load().turned_at;
        snap.map_or_else(
            || self.shared.ui.presented_hits.load().geometry_generation,
            |s| s.geometry_generation,
        ) >= bound
    }

    fn route_idle_hover(
        &mut self,
        pos: [f32; 2],
        scale: f32,
        modifiers: KeyModifiers,
        time: InputTimestamp,
        emit: &mut impl FnMut(RouterAction),
    ) {
        if !self.hits_ready(None) {
            self.withdraw_content_hover(emit);
        } else if let Some((menu, curve)) = self.active_menu() && menu.contains(pos, curve) {
            self.menu_hover(menu.generation, pos, modifiers, emit);
        } else {
            self.hover_at(pos, scale, modifiers, time, emit);
        }
    }

    pub fn store_layout(
        &mut self,
        mut layout: ShellLayout,
        input_ns: u64,
        emit: impl FnMut(RouterAction),
    ) -> Arc<ShellLayout> {
        let prev = self.shared.shell.layout.load_full();
        let (turned, turned_at) = layout.next_turned_at(&prev);
        layout.turned_at = turned_at;
        let next = Arc::new(layout);
        if turned {
            self.route(emit, |router, mut emit| router.suspend_contacts(TouchCancelReason::Turn, prev.scale as f32, InputTimestamp::same(input_ns), &mut emit));
        }
        self.shared.shell.layout.store(Arc::clone(&next));
        next
    }

    pub fn has_live_contacts(&self) -> bool {
        self.pointer_capture.is_some_and(|(target, _)| !target.is_ignored())
            || self.touch_contacts.values().any(|(_, c)| !c.target.is_ignored())
            || !self.pending_touch.is_empty()
            || self.pen_captures.values().any(|c| !c.target.is_ignored())
            || !self.trackpad_touches.is_empty()
            || self.pinch_scale.is_some()
            || self.content_hover.is_some()
            || self.pointer_over_chrome
            || self.pen_over_chrome
            || self.pen_side_button != content_input::PressButton::Primary
            || self.has_active_menu()
    }

    pub fn end_contacts_for_turn(&mut self, input_ns: u64, emit: impl FnMut(RouterAction)) {
        let scale = self.shared.shell.layout.load().scale as f32;
        self.route(emit, |router, mut emit| router.suspend_contacts(TouchCancelReason::Turn, scale, InputTimestamp::same(input_ns), &mut emit));
    }

    fn suspend_contacts(
        &mut self,
        reason: TouchCancelReason,
        scale: f32,
        time: InputTimestamp,
        emit: &mut impl FnMut(RouterAction),
    ) {
        self.stop_canvas_scroll(&mut *emit);
        let pending = std::mem::take(&mut self.pending_touch);
        let active: Vec<_> = self
            .active_touch_positions()
            .into_iter()
            .map(|(id, _)| {
                self.arbiter.suppress_touch(id);
                (id, Some(reason))
            })
            .collect();
        self.cancel_active_touches(&active, false, scale, time, emit);
        self.retire_buffered_touch_terminals(pending, true);
        self.cancel_pointer_and_pens(scale, time, emit);
        if reason == TouchCancelReason::Turn {
            self.withdraw_content_hover(&mut *emit);
            self.shared.shell.remember_hover(None);
            if std::mem::take(&mut self.pointer_over_chrome) {
                self.ui_tx.send(ShellUiMsg::PointerHover {
                    position_logical: None,
                    source: Some(MOUSE_HOVER),
                    modifiers: KeyModifiers::default(),
                    input_ns: time.event_ns,
                });
            }
            if std::mem::take(&mut self.pen_over_chrome) {
                self.ui_tx.send(ShellUiMsg::PointerHover {
                    position_logical: None,
                    source: None,
                    modifiers: KeyModifiers::default(),
                    input_ns: time.event_ns,
                });
            }
            if let Some((menu, _)) = self.active_menu() {
                self.apply_surface_dismissal(Arc::from([ctk_scene::SurfaceId::menu(menu.generation)]), time.event_ns);
            }
            emit(RouterAction::ContentEndHeldPens);
        } else {
            emit(RouterAction::ContentBlur);
        }
    }

    fn cancel_pointer_and_pens(&mut self, scale: f32, time: InputTimestamp, emit: &mut dyn FnMut(RouterAction)) {
        self.dispatch(RouterInput::PointerCancel { scale, time }, None, &mut *emit);
        for (_, (id, position_physical)) in self.trackpad_touches.drain() {
            if !self.trackpad_ignored {
                emit(RouterAction::ContentTrackpadTouch { id, phase: PointerPhase::Cancel, position_physical, time_ns: time.event_ns });
            }
        }
        let tools: Vec<u64> = self.pen_captures.keys().copied().collect();
        for tool_id in tools {
            if let Some(capture) = self.pen_captures.get_mut(&tool_id) {
                let (pos, old_target) = (capture.pos, capture.target);
                capture.target = CaptureTarget::Suppressed;
                capture.deferred = PendingDismissal::default();
                self.cancel_capture(old_target, PointerSource::Pen { tool_id }, pos, time.event_ns);
            }
        }
        self.arbiter.end_live_pens();
        self.cancel_pen_side_button([0.0, 0.0], time.event_ns);
    }

    fn cancel_pen_side_button(&mut self, position_logical: [f32; 2], input_ns: u64) {
        self.pending_pen_button_leave = None;
        if self.pen_side_button != content_input::PressButton::Primary {
            self.pen_side_button = content_input::PressButton::Primary;
            self.ui_tx.send(ShellUiMsg::PenButton {
                button: content_input::PressButton::Primary,
                position_logical,
                canceled: true,
                input_ns,
            });
        }
    }

    fn end_contacts(&mut self, scale: f32, time: InputTimestamp, emit: &mut dyn FnMut(RouterAction)) {
        self.dispatch(RouterInput::TouchCancelAll { scale, time }, None, &mut *emit);
        self.cancel_pointer_and_pens(scale, time, emit);
    }

    fn withdraw_content_hover(&mut self, emit: &mut impl FnMut(RouterAction)) {
        if self.content_hover.take().is_some() {
            emit(RouterAction::ContentPointerHover(None));
        }
    }

    fn leave_content_source(&mut self, source: PointerSource, emit: &mut impl FnMut(RouterAction)) {
        if self.content_hover == Some(source) { self.withdraw_content_hover(emit); }
    }

    pub fn pointer_logical(&self) -> [f32; 2] {
        self.pointer_logical
    }

    pub fn has_pointer_capture(&self) -> bool {
        self.pointer_capture.is_some()
    }

    pub fn begin_mouse_press(&mut self, emit: impl FnMut(RouterAction)) -> bool {
        let accepted = self.pointer_capture.is_none();
        if accepted {
            self.route(emit, |router, mut emit| router.flush_touch(&mut emit));
        }
        accepted
    }

    pub fn pointer_captured_by_ui(&self) -> bool {
        matches!(self.pointer_capture, Some((CaptureTarget::Ui, _)))
    }

    fn end_active_pinch(&mut self, time_ns: u64, emit: &mut impl FnMut(RouterAction)) {
        if let Some(scale) = self.pinch_scale.take() {
            let explicit_end = std::mem::take(&mut self.pinch_explicit_end);
            emit(RouterAction::ContentPinch {
                phase: GesturePhase::Cancel, origin_physical: [0.0; 2], delta_physical: [0.0; 2],
                scale, rotation: 0.0, time_ns, explicit_end,
            });
        }
    }

    pub fn has_active_touches(&self) -> bool {
        !self.touch_contacts.is_empty() || !self.pending_touch.is_empty()
    }

    pub fn hits_ui(&self, pos: [f32; 2], kind: ctk_scene::HitPointerKind) -> bool {
        if !self.hits_ready(None) {
            return false;
        }
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        self.active_menu_in(&snap, &sync).is_some_and(|m| m.contains(pos, snap.regions.corner_curve()))
            || snap.opaque_hit_for(pos, kind).is_some()
    }

    pub fn window_part_at(&self, pos: [f32; 2]) -> Option<ctk_scene::WindowPart> {
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        let inactive = sync.inactive_popups_in(&snap);
        (!snap.regions.has_active_popup(&inactive))
            .then(|| snap.regions.window_part_at(pos))
            .flatten()
    }

    pub fn caption_band(&self) -> Option<f32> {
        self.shared.ui.presented_hits.load().regions.caption_band()
    }

    fn canvas_plan_in(&self, snap: &crate::state::PresentedHitSnapshot, ignored: &[ctk_scene::SurfaceId]) -> Option<ctk_scene::CanvasSurfacePlan> {
        if ignored.is_empty() { snap.regions.canvas_plan().cloned() } else { ctk_scene::CanvasSurfacePlan::from_entries(snap.regions.surfaces(), ignored) }
    }

    fn is_live_touch_adjustment(id: u64, c: &ContactCapture, drained: &[u64]) -> bool {
        c.target == CaptureTarget::Ui && c.adjustment && !drained.contains(&id)
    }

    fn has_adjustment_capture(&self, exclude_touch: Option<i32>, exclude_mouse: bool, exclude_pen: Option<u64>) -> bool {
        let drained = self.shared.ui.drained_touches();
        (!exclude_mouse && matches!(self.pointer_capture, Some((CaptureTarget::Ui, _))) && self.pointer_adjustment)
            || self.touch_contacts.iter().any(|(&s, (id, c))| Some(s) != exclude_touch && Self::is_live_touch_adjustment(*id, c, &drained))
            || self.pen_captures.iter().any(|(&id, c)| Some(id) != exclude_pen && c.target == CaptureTarget::Ui && c.adjustment)
    }

    fn has_content_pen_capture(&self) -> bool {
        self.pen_captures.values().any(|c| c.target == CaptureTarget::Content)
            && self.pen_captures.values().all(|c| c.target == CaptureTarget::Content || c.target.is_ignored())
    }

    fn has_ui_adjustment_pen_capture(&self) -> bool {
        self.pen_captures.values().any(|c| c.target == CaptureTarget::Ui && c.adjustment)
            && self.pen_captures.values().all(|c| (c.target == CaptureTarget::Ui && c.adjustment) || c.target.is_ignored())
    }

    fn release_route_pin(&self, route: PressRoute) {
        if let PressRoute::Ui { presentation, .. } = route {
            self.shared.ui.unpin_scene(presentation.scene_seq, 1);
        }
    }

    fn clear_adjustment_popup_dismissals(&mut self) {
        for (_, c) in self.touch_contacts.values_mut() {
            if c.target == CaptureTarget::Ui && c.adjustment { c.deferred = PendingDismissal::default(); }
        }
        for c in self.pen_captures.values_mut() {
            if (c.target == CaptureTarget::Ui && c.adjustment) || c.target == CaptureTarget::Content {
                c.deferred = PendingDismissal::default();
            }
        }
    }

    fn pen_canvas_plan_with_held_popup(
        &self,
        snap: &crate::state::PresentedHitSnapshot,
        inactive_popups: &[ctk_scene::SurfaceId],
        pen_pos: [f32; 2],
        tilt: [f32; 2],
    ) -> Option<ctk_scene::SurfaceDecision> {
        if self.arbiter.policy().ignore_fingers_on_controls { return None; }
        let geometry = self.shared.shell.layout.load().palm_geometry();
        let drained = self.shared.ui.drained_touches();
        let mut any = false;
        let adjusted: Vec<ctk_scene::SurfaceEntry> = snap.regions.surfaces().iter().copied().map(|mut e| {
            if !inactive_popups.contains(&e.id)
                && e.preset.allows_pen_with_adjustment()
                && self.touch_contacts.values().any(|(id, c)| {
                    Self::is_live_touch_adjustment(*id, c, &drained)
                        && c.surface == Some(e.id)
                        && !self.arbiter.in_palm_zone_for_down(pen_pos, Some(tilt), c.pos, geometry)
                })
            {
                e.preset = ctk_scene::SurfacePreset::POPUP_PASS_THROUGH;
                any = true;
            }
            e
        }).collect();
        any.then(|| ctk_scene::CanvasSurfacePlan::decide_for(&adjusted, ctk_scene::HitPointerKind::Pen, inactive_popups))
    }

    fn classify_press(&self, snap: Option<&Arc<crate::state::PresentedHitSnapshot>>, query: PressQuery) -> PressRoute {
        let is_touch = query.kind == ctk_scene::HitPointerKind::Touch;
        let sync = self.shared.ui.surface_sync();
        let mut route = self.shared.ui.classify_presented_scene_in(snap, |snap| {
            let curve = snap.regions.corner_curve();
            let controls_ignored = is_touch && query.controls_ignored && !snap.regions.preferences_open();
            if let Some(menu) = self.active_menu_in(snap, &sync) && let Some(pane) = menu.hit_pane(query.pos, curve) {
                return (PressRoute::Menu { generation: menu.generation, rows_id: pane.rows_id, row: pane.hit_row(query.pos), controls_ignored }, false);
            }
            let inactive_popups = sync.inactive_popups_in(snap);
            let top = snap.opaque_hit_for(query.pos, query.kind);
            if let Some(top) = top {
                if top.surface.is_some_and(|id| {
                    id.owner != ctk_scene::SurfaceOwner::Session && !sync.is_live(id)
                }) {
                    return (PressRoute::Dismiss { popups_down: Arc::default(), popups_up: Arc::default(), on_interface: true }, false);
                }
                if controls_ignored && !top.allow_finger { return (PressRoute::Ignored, false); }
                let decision = if query.allow_dismiss && !snap.regions.surfaces().is_empty() {
                    snap.regions.decide_popups(
                        ctk_scene::SurfacePress::control(top.surface, top.steer.map(ctk_scene::SteerTarget::keep), query.kind, query.primary)
                            .with_menu_trigger(top.menu_trigger),
                        &inactive_popups,
                    )
                } else { ctk_scene::PopupDecision::default() };
                if decision.blocks_target {
                    return (PressRoute::Dismiss { popups_down: decision.down, popups_up: decision.up, on_interface: true }, false);
                }
                let exclusive = is_touch && top.exclusive_touch;
                let adjustment = query.primary && top.live_adjustment && !exclusive;
                let (popup_down, popup_up, popup_state) = if adjustment && query.other_adjustment {
                    (Arc::default(), Arc::default(), decision.state.without_dismissals())
                } else {
                    (decision.down, decision.up, decision.state)
                };
                return (PressRoute::Ui { presentation: Arc::clone(snap), popup_down, popup_up, popup_state, exclusive, adjustment, surface: top.surface }, true);
            }
            let mut canvas_plan = query.allow_dismiss.then(|| self.canvas_plan_in(snap, &inactive_popups)).flatten();
            if query.kind == ctk_scene::HitPointerKind::Pen && query.primary
                && let Some(tilt) = query.pen_tilt
                && canvas_plan.as_ref().is_some_and(|p| p.pen.blocks_canvas)
                && let Some(recomputed) = self.pen_canvas_plan_with_held_popup(snap, &inactive_popups, query.pos, tilt)
                && let Some(plan) = canvas_plan.as_mut()
            {
                plan.pen = recomputed;
            }
            if let Some(sp) = canvas_plan.as_ref().map(|p| p.for_pointer(query.kind))
                && sp.blocks_canvas && !sp.pending_touch_chord && (!sp.popup_down.is_empty() || !sp.popup_up.is_empty())
            {
                return (PressRoute::Dismiss { popups_down: Arc::clone(&sp.popup_down), popups_up: Arc::clone(&sp.popup_up), on_interface: false }, false);
            }
            let edge_candidate = is_touch.then(|| snap.regions.edge_candidate().filter(|c| c.strip_contains(query.pos)).cloned()).flatten();
            let pin_edge = edge_candidate.is_some();
            (PressRoute::Content { presentation: Arc::clone(snap), edge_candidate: edge_candidate.map(|c| (c, PinnedPresentation::from_pinned(&self.shared, Arc::clone(snap)))), canvas_plan: canvas_plan.map(Box::new) }, pin_edge)
        });
        if let PressRoute::Content { edge_candidate, .. } = &mut route
            && edge_candidate.as_ref().is_some_and(|(c, _)| c.excluded(query.pos))
        {
            *edge_candidate = None;
        }
        route
    }

    fn commit_pending_dismissal(&mut self, pending: PendingDismissal, input_ns: u64) {
        if pending.is_empty() { return; }
        self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&pending.popups, &pending.surfaces), input_ns);
    }

    fn resolve_close_in(
        &self,
        snap: &crate::state::PresentedHitSnapshot,
        sync: &crate::state::SurfaceSyncSnapshot,
        ids: &[ctk_scene::SurfaceId],
    ) -> (Vec<ctk_scene::SurfaceEntry>, Vec<ctk_scene::SurfaceId>) {
        let active: Vec<_> = snap.regions.surfaces().iter().copied()
            .filter(|e| sync.is_live(e.id) && !(e.preset.is_popup() && sync.is_dismissed_blocking(e.id)))
            .collect();
        let resolved = ctk_scene::resolve_close_ids(&active, ids);
        (active, resolved)
    }

    fn resolve_pass_through_down(&self, snap: &crate::state::PresentedHitSnapshot, ids: Arc<[ctk_scene::SurfaceId]>) -> Arc<[ctk_scene::SurfaceId]> {
        if ids.is_empty() { return ids; }
        let sync = self.shared.ui.surface_sync();
        let (_, resolved) = self.resolve_close_in(snap, &sync, &ids);
        if resolved.is_empty() { Arc::default() } else { Arc::from(resolved) }
    }

    fn apply_surface_dismissal(&mut self, ids: Arc<[ctk_scene::SurfaceId]>, input_ns: u64) {
        if ids.is_empty() { return; }
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        let (active, resolved) = self.resolve_close_in(&snap, &sync, &ids);
        let fresh: Vec<(ctk_scene::SurfaceId, bool)> = resolved
            .into_iter()
            .filter(|id| !sync.is_sent(*id))
            .filter_map(|id| {
                let entry = active.iter().find(|e| e.id == id)?;
                let blocking_popup = entry.preset.is_popup()
                    && entry.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse);
                Some((id, blocking_popup))
            })
            .collect();
        if fresh.is_empty() { return; }
        let dismiss_seq = self.shared.ui.note_sent_dismiss(&fresh);
        let ids: Arc<[ctk_scene::SurfaceId]> = fresh.into_iter().map(|(id, _)| id).collect();
        self.note_ui_input(input_ns);
        self.ui_tx.send(ShellUiMsg::SurfacesDismissed { ids, dismiss_seq, input_ns });
    }

    pub fn has_active_menu(&self) -> bool {
        self.active_menu().is_some()
    }

    pub fn has_consuming_popup(&self) -> bool {
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        let inactive = sync.inactive_popups_in(&snap);
        snap.regions.has_blocking_popup(&inactive)
    }

    fn active_menu_in<'a>(
        &self,
        snap: &'a crate::state::PresentedHitSnapshot,
        sync: &crate::state::SurfaceSyncSnapshot,
    ) -> Option<&'a ctk_scene::PresentedMenu> {
        let menu = snap.regions.menu()?;
        sync.menu_active(menu.generation).then_some(menu)
    }

    fn active_menu(&self) -> Option<(ctk_scene::PresentedMenu, ctk_scene::CornerCurve)> {
        let snap = self.shared.ui.presented_hits.load();
        let sync = self.shared.ui.surface_sync();
        self.active_menu_in(&snap, &sync).cloned().map(|menu| (menu, snap.regions.corner_curve()))
    }

    fn send_menu_click(
        &mut self,
        generation: u64,
        rows_id: u64,
        row: Option<usize>,
        source: PointerSource,
        position_logical: [f32; 2],
        input_ns: u64,
    ) {
        self.note_ui_input(input_ns);
        self.ui_tx.send(ShellUiMsg::MenuPointerClick { generation, rows_id, row, source, position_logical, input_ns });
    }

    fn menu_hover(&mut self, generation: u64, pos: [f32; 2], modifiers: KeyModifiers, emit: &mut impl FnMut(RouterAction)) {
        self.flush_touch(emit);
        self.withdraw_content_hover(emit);
        self.remember_hover(pos, MOUSE_HOVER, modifiers);
        self.pointer_over_chrome = false;
        self.ui_tx.send(ShellUiMsg::MenuPointerMotion { generation, position_logical: pos });
    }

    fn hover_at(&mut self, pos: [f32; 2], scale: f32, modifiers: KeyModifiers, time: InputTimestamp, emit: &mut impl FnMut(RouterAction)) {
        self.remember_hover(pos, MOUSE_HOVER, modifiers);
        let over_ui = self.hits_ui(pos, ctk_scene::HitPointerKind::Mouse);
        if over_ui || self.pointer_over_chrome || self.tooltip_generation.is_some() {
            self.pointer_over_chrome = over_ui;
            if over_ui { self.note_ui_input(time.event_ns); }
            self.ui_tx.send(ShellUiMsg::PointerHover { position_logical: Some(pos), source: Some(MOUSE_HOVER), modifiers, input_ns: time.event_ns });
        }
        if over_ui {
            self.withdraw_content_hover(emit);
        } else {
            self.content_hover = Some(MOUSE_HOVER);
            emit(RouterAction::ContentPointerHover(Some((
                Point::<WindowLogical>::from_array(pos).to_physical(OutputScale::new(scale)).to_array(),
                time.receipt_ns,
            ))));
        }
    }

    fn remember_hover(&self, pos: [f32; 2], source: PointerSource, modifiers: KeyModifiers) {
        self.shared.shell.remember_hover(pos.iter().all(|v| v.is_finite())
            .then_some(PointerHoverSample { pos, source, modifiers }));
    }

    pub fn capture_pen_for_ui(&mut self, tool_id: u64) {
        self.pen_captures
            .insert(tool_id, ContactCapture::new(self.pointer_logical, CaptureTarget::Ui));
    }

    pub fn popup_generation(&self, slot: PopupSlot) -> Option<u64> {
        let PopupSlot::Tooltip = slot;
        self.tooltip_generation
    }

    pub fn try_secondary_click(
        &mut self,
        source: PointerSource,
        position_logical: Option<[f32; 2]>,
        modifiers: KeyModifiers,
        input_ns: u64,
        emit: impl FnMut(RouterAction),
    ) -> bool {
        if !self.hits_ready(None) || (matches!(source, PointerSource::Mouse { .. }) && self.pointer_capture.is_some()) {
            return false;
        }
        self.route(emit, |router, mut emit| router.flush_touch(&mut emit));
        let pos = position_logical.unwrap_or(self.pointer_logical);
        let is_mouse = matches!(source, PointerSource::Mouse { .. });
        let kind = source.pointer_kind();
        match self.classify_press(None, PressQuery { pos, kind, allow_dismiss: true, primary: false, controls_ignored: false, other_adjustment: false, pen_tilt: None }) {
            PressRoute::Ignored => false,
            PressRoute::Menu { .. } => !is_mouse,
            PressRoute::Dismiss { popups_down, popups_up, .. } => {
                if is_mouse { return false; }
                self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&popups_down, &popups_up), input_ns);
                true
            }
            PressRoute::Content { canvas_plan, .. } => {
                if is_mouse { return false; }
                canvas_plan.is_some_and(|plan| {
                    let sp = plan.for_pointer(kind);
                    self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&sp.all_popups(), &sp.all_surfaces()), input_ns);
                    sp.blocks_canvas
                })
            }
            PressRoute::Ui { presentation, popup_down, popup_up, popup_state, .. } => {
                self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&popup_down, &popup_up), input_ns);
                self.note_ui_input(input_ns);
                self.ui_tx.send(ShellUiMsg::PointerSecondary { source, position_logical: pos, modifiers, presentation: Some(presentation), popup_state, input_ns });
                true
            }
        }
    }

    pub fn cancel_ui_captures(&mut self, input_ns: u64) -> (Vec<i32>, Vec<u64>) {
        let retires = |target: CaptureTarget| {
            target.is_ui() || matches!(target, CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss)
        };
        if let Some((target, button)) = self.pointer_capture
            && retires(target)
        {
            self.pointer_capture = None;
            self.cancel_capture(target, PointerSource::Mouse { button }, self.pointer_logical, input_ns);
        }
        let mut ui_touch_slots = Vec::new();
        let cancel_slots: Vec<_> = self
            .touch_contacts
            .iter()
            .filter_map(|(&slot, (id, capture))| retires(capture.target).then_some((slot, *id, capture.target, capture.pos)))
            .collect();
        for (slot, id, target, pos) in cancel_slots {
            self.touch_contacts.remove(&slot);
            self.retire_touch_in_arbiter(id, PointerPhase::Cancel, Some(pos));
            if target.is_ui() { ui_touch_slots.push(slot); }
            if matches!(target, CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss) {
                self.cancel_pending_slot(slot);
            } else {
                self.cancel_capture(target, PointerSource::Touch { id }, pos, input_ns);
            }
        }
        let pen_entries: Vec<_> = self
            .pen_captures
            .iter()
            .filter_map(|(&tool_id, capture)| retires(capture.target).then_some((tool_id, capture.target, capture.pos)))
            .collect();
        let mut pen_tools = Vec::new();
        for (tool_id, target, pos) in pen_entries {
            self.pen_captures.remove(&tool_id);
            if target == CaptureTarget::Ui { pen_tools.push(tool_id); }
            self.cancel_capture(target, PointerSource::Pen { tool_id }, pos, input_ns);
        }
        (ui_touch_slots, pen_tools)
    }

    fn cancel_capture(
        &mut self,
        target: CaptureTarget,
        source: PointerSource,
        pos: [f32; 2],
        input_ns: u64,
    ) {
        match target {
            CaptureTarget::Ui | CaptureTarget::ExclusiveUi => {
                if matches!(source, PointerSource::Pen { .. }) {
                    self.pen_over_chrome = false;
                }
                self.deliver_ui_pointer(
                    PointerPhase::Cancel,
                    source,
                    pos,
                    KeyModifiers::default(),
                    None,
                    None,
                    input_ns,
                );
            }
            CaptureTarget::Menu { generation, rows_id, row }
                if !matches!(source, PointerSource::Mouse { .. }) =>
            {
                self.send_menu_contact(
                    generation,
                    rows_id,
                    row,
                    source,
                    PointerPhase::Cancel,
                    pos,
                    input_ns,
                    PalmTouch::NONE,
                );
            }
            CaptureTarget::EdgeBack => self.cancel_edge_back(input_ns),
            _ => {}
        }
    }

    pub fn set_popup_generation(&mut self, slot: PopupSlot, generation: Option<u64>) {
        let PopupSlot::Tooltip = slot;
        self.tooltip_generation = generation;
    }

    pub fn note_ui_input(&self, input_ns: u64) {
        self.shared
            .telemetry
            .newest_ui_input_ns
            .store(input_ns, Ordering::Release);
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_ui_pointer(
        &self,
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        input_ns: u64,
    ) {
        self.deliver_ui_pointer_with(phase, source, position_logical, modifiers, press_grant, presentation, ctk_scene::PopupPressState::NONE, input_ns, false, PalmTouch::NONE);
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_ui_pointer_with(
        &self,
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
        window_leave: bool,
        palm: PalmTouch,
    ) {
        self.note_ui_input(input_ns);
        let input_seq = self.shared.shell.alloc_input_seq();
        self.ui_tx.send(ShellUiMsg::Pointer {
            phase,
            source,
            position_logical,
            modifiers,
            press_grant,
            presentation,
            popup_state,
            input_ns,
            input_seq,
            window_leave,
            palm,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_pointer(
        &self,
        (target, button): (CaptureTarget, MouseButton),
        phase: PointerPhase,
        window_leave: bool,
        scale: f32,
        modifiers: KeyModifiers,
        time: InputTimestamp,
        emit: &mut impl FnMut(RouterAction),
    ) {
        let pos = self.pointer_logical;
        match target {
            CaptureTarget::Ui => self.deliver_ui_pointer_with(
                phase, PointerSource::Mouse { button }, pos, modifiers, None, None,
                ctk_scene::PopupPressState::NONE, time.event_ns, window_leave, PalmTouch::NONE,
            ),
            CaptureTarget::Content => emit(RouterAction::ContentPointer {
                id: 1, phase, button,
                position_physical: Point::<WindowLogical>::from_array(pos).to_physical(OutputScale::new(scale)).to_array(),
                time,
                dismiss_surfaces: Arc::default(),
            }),
            CaptureTarget::ExclusiveUi | CaptureTarget::ContentNav | CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss | CaptureTarget::Menu { .. } | CaptureTarget::PopupDismissal | CaptureTarget::Suppressed | CaptureTarget::Swallowed => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_touch(
        &mut self,
        target: CaptureTarget,
        id: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        scale: f32,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        time: InputTimestamp,
        palm: PalmTouch,
        content: &mut Vec<ContentTouch>,
    ) {
        self.deliver_touch_with_reason(
            target, id, phase, position_logical, scale, press_grant, presentation, time, palm, TouchCancelReason::Rollback, content,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_touch_with_reason(
        &mut self,
        target: CaptureTarget,
        id: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        scale: f32,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        time: InputTimestamp,
        palm: PalmTouch,
        cancel_reason: TouchCancelReason,
        content: &mut Vec<ContentTouch>,
    ) {
        self.deliver_touch_full(target, id, phase, position_logical, scale, press_grant, presentation, time, palm, cancel_reason, Arc::default(), content);
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_touch_full(
        &mut self, target: CaptureTarget, id: u64, phase: PointerPhase, position_logical: [f32; 2], scale: f32,
        press_grant: Option<PressGrant>, presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        time: InputTimestamp, palm: PalmTouch, cancel_reason: TouchCancelReason,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>, content: &mut Vec<ContentTouch>,
    ) {
        if matches!(target, CaptureTarget::Content | CaptureTarget::ContentNav) {
            let slop = if phase == PointerPhase::Down {
                presentation.as_ref().map_or_else(|| self.shared.ui.presented_hits.load().regions.touch_slop(), |p| p.regions.touch_slop())
            } else { 0.0 };
            self.content_pair.observe(id, phase, position_logical, slop);
        }
        match target {
            CaptureTarget::Ui | CaptureTarget::ExclusiveUi => self.deliver_ui_pointer_with(
                phase, PointerSource::Touch { id }, position_logical, KeyModifiers::default(),
                press_grant, presentation, ctk_scene::PopupPressState::NONE, time.event_ns, false, palm,
            ),
            CaptureTarget::Content | CaptureTarget::ContentNav => content.push(ContentTouch {
                route: match self.content_touch_candidate {
                    Some((active, revision)) if active == id && target == CaptureTarget::Content => ContactRoute::SingleGesture(revision),
                    _ => ContactRoute::Direct,
                },
                id,
                phase,
                position_physical: Point::<WindowLogical>::from_array(position_logical)
                    .to_physical(OutputScale::new(scale))
                    .to_array(),
                time,
                cancel_reason,
                navigation_only: target == CaptureTarget::ContentNav,
                dismiss_surfaces: if phase == PointerPhase::Down {
                    dismiss_surfaces
                } else {
                    Arc::default()
                },
            }),
            CaptureTarget::Menu { generation, rows_id, row } => {
                self.send_menu_contact(
                    generation,
                    rows_id,
                    row,
                    PointerSource::Touch { id },
                    phase,
                    position_logical,
                    time.event_ns,
                    palm,
                );
            }
            CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss | CaptureTarget::PopupDismissal | CaptureTarget::Suppressed | CaptureTarget::Swallowed => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send_menu_contact(
        &self,
        generation: u64,
        rows_id: u64,
        row: Option<usize>,
        source: PointerSource,
        phase: PointerPhase,
        pos: [f32; 2],
        input_ns: u64,
        palm: PalmTouch,
    ) {
        if self.active_menu().is_some_and(|(m, _)| m.generation == generation) {
            self.note_ui_input(input_ns);
            self.ui_tx.send(ShellUiMsg::MenuGesture {
                generation,
                rows_id,
                gesture: PopupGesture::Touch {
                    source,
                    phase,
                    row: (phase == PointerPhase::Down).then_some(row).flatten(),
                    pos,
                    palm,
                },
                input_ns,
            });
        }
    }

    fn send_back_gesture(&self, phase: BackGesturePhase, input_ns: u64) {
        self.note_ui_input(input_ns);
        self.ui_tx.send(ShellUiMsg::BackGesture { phase, input_ns });
    }

    fn cancel_edge_back(&mut self, input_ns: u64) {
        let was_claimed = self.edge_back.is_claimed();
        self.edge_back.reset();
        self.edge_back_contact = None;
        if was_claimed {
            self.send_back_gesture(BackGesturePhase::Cancelled, input_ns);
        }
    }

    fn release_edge_back_for_second_touch(
        &mut self,
        new_slot: i32,
        time: InputTimestamp,
        content: &mut Vec<ContentTouch>,
    ) {
        let Some(contact) = self.edge_back_contact.take() else { return };
        self.cancel_edge_back(time.event_ns);
        if new_slot == contact.slot {
            return;
        }
        let moved_pos = self.touch_contacts.get_mut(&contact.slot).map(|(_, c)| {
            c.target = CaptureTarget::Content;
            c.pos
        });
        self.deliver_touch_full(
            CaptureTarget::Content,
            contact.id,
            PointerPhase::Down,
            contact.down_pos,
            contact.scale,
            None,
            None,
            contact.down_time,
            PalmTouch::NONE,
            TouchCancelReason::Rollback,
            contact.dismiss_surfaces,
            content,
        );
        if let Some(pos) = moved_pos && pos != contact.down_pos {
            self.deliver_touch(
                CaptureTarget::Content,
                contact.id,
                PointerPhase::Move,
                pos,
                contact.scale,
                None,
                None,
                time,
                PalmTouch::NONE,
                content,
            );
        }
    }

    fn edge_back_event(
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        time: InputTimestamp,
    ) -> ctk::PointerEvent {
        ctk::PointerEvent::from_source(PointerSource::Touch { id }, phase, pos, viewport, time.event_ns)
            .with_device_ns(time.event_ns)
    }

    #[allow(clippy::too_many_arguments)]
    fn try_arm_edge_back(
        &mut self,
        slot: i32,
        id: u64,
        pos: [f32; 2],
        scale: f32,
        time: InputTimestamp,
        cfg: crate::state::EditorEdgeBack,
        viewport: [f32; 2],
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
        ) -> bool {
        self.edge_back.reset();
        let event = Self::edge_back_event(id, PointerPhase::Down, pos, viewport, time).with_policy(cfg.policy);
        let step = self
            .edge_back
            .pointer_both_edges(&event, true, cfg.insets, |p| cfg.blocked.iter().any(|r| r.contains(p)));
        if step == ctk::EdgeBackStep::Tracking {
            self.edge_back_contact = Some(EdgeBackContact {
                slot,
                id,
                down_pos: pos,
                down_time: time,
                scale,
                viewport,
                insets: cfg.insets,
                blocked: cfg.blocked,
                dismiss_surfaces,
            });
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_edge_back(
        &mut self,
        slot: i32,
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        scale: f32,
        time: InputTimestamp,
        content: &mut Vec<ContentTouch>,
    ) -> bool {
        let Some(contact) = self
            .edge_back_contact
            .as_ref()
            .filter(|contact| contact.slot == slot && contact.id == id)
            .cloned()
        else {
            return false;
        };
        let was_claimed = self.edge_back.is_claimed();
        let enabled = self.shared.ui.presented_hits.load().editor_edge_back.is_some();
        let event = Self::edge_back_event(id, phase, pos, contact.viewport, time);
        let step = self
            .edge_back
            .pointer_both_edges(&event, enabled, contact.insets, |p| contact.blocked.iter().any(|r| r.contains(p)));
        match step {
            ctk::EdgeBackStep::Tracking => false,
            ctk::EdgeBackStep::Claimed => {
                if let Some((_, c)) = self.touch_contacts.get_mut(&slot) {
                    c.deferred = PendingDismissal::default();
                }
                self.content_touch_candidate = None;
                self.send_back_gesture(BackGesturePhase::Started, time.event_ns);
                self.send_back_gesture(
                    BackGesturePhase::Progress(self.edge_back.progress(pos, contact.viewport[0])),
                    time.event_ns,
                );
                false
            }
            ctk::EdgeBackStep::Dragging => {
                self.send_back_gesture(
                    BackGesturePhase::Progress(self.edge_back.progress(pos, contact.viewport[0])),
                    time.event_ns,
                );
                false
            }
            ctk::EdgeBackStep::Committed => {
                self.edge_back_contact = None;
                self.send_back_gesture(BackGesturePhase::Committed, time.event_ns);
                false
            }
            ctk::EdgeBackStep::Cancelled => {
                self.edge_back_contact = None;
                self.send_back_gesture(BackGesturePhase::Cancelled, time.event_ns);
                false
            }
            ctk::EdgeBackStep::Ignored => {
                self.edge_back_contact = None;
                if !was_claimed && matches!(phase, PointerPhase::Move | PointerPhase::Up) {
                    if let Some((_, c)) = self.touch_contacts.get_mut(&slot) {
                        c.target = CaptureTarget::Content;
                    }
                    self.deliver_touch_full(
                        CaptureTarget::Content,
                        contact.id,
                        PointerPhase::Down,
                        contact.down_pos,
                        contact.scale,
                        None,
                        None,
                        contact.down_time,
                        PalmTouch::NONE,
                        TouchCancelReason::Rollback,
                        contact.dismiss_surfaces,
                        content,
                    );
                    self.deliver_touch(
                        CaptureTarget::Content,
                        id,
                        phase,
                        pos,
                        scale,
                        None,
                        None,
                        time,
                        PalmTouch::NONE,
                        content,
                    );
                    true
                } else {
                    false
                }
            }
        }
    }

    fn replay_pending_to_content(
        &mut self,
        target: CaptureTarget,
        record: &PendingTouchRecord,
        content: &mut Vec<ContentTouch>,
    ) {
        self.deliver_touch_full(
            target, record.id, PointerPhase::Down, record.down_pos, record.scale,
            None, None, record.down_time, PalmTouch::NONE, TouchCancelReason::Rollback,
            Arc::clone(&record.dismiss_surfaces), content,
        );
        for &(pos, time) in &record.moves {
            self.deliver_touch(target, record.id, PointerPhase::Move, pos, record.scale, None, None, time, PalmTouch::NONE, content);
        }
    }

    fn claim_pending_edge(&mut self, mut pending: PendingEdgeContact, pos: [f32; 2], time: InputTimestamp) {
        let presentation = pending.presentation.take().expect("pinned edge presentation").into_snapshot_pinned();
        self.note_ui_input(time.event_ns);
        self.ui_tx.send(ShellUiMsg::EdgeClaimBegin {
            claim: ctk::EdgeClaim {
                source: PointerSource::Touch { id: pending.record.id },
                axis: if pending.candidate.axis == 0 { ctk::GestureAxis::Horizontal } else { ctk::GestureAxis::Vertical },
                revision: pending.candidate.revision,
                grip_binding: pending.candidate.grip_binding,
                down_pos: pending.record.down_pos,
                down_ns: pending.record.down_time.event_ns,
                pos,
                input_ns: time.event_ns,
            },
            presentation,
        });
    }

    fn finish_pending_content(
        &mut self,
        record: PendingTouchRecord,
        plan: Option<ctk_scene::CanvasSurfacePlan>,
        end: Option<(PointerPhase, ContactCapture, f32, InputTimestamp)>,
        time_ns: u64,
        content: &mut Vec<ContentTouch>,
    ) {
        let deferred = match &end {
            Some((_, capture, ..)) => capture.deferred.clone(),
            None => self.touch_contacts.get(&record.slot).map_or_else(PendingDismissal::default, |(_, c)| c.deferred.clone()),
        };
        let blocks = plan.as_ref().is_some_and(|p| p.touch.blocks_canvas);
        let combined = match plan {
            Some(p) => deferred.with_surfaces(p.touch.surface_up),
            None => deferred,
        };
        if blocks {
            if matches!(end, Some((PointerPhase::Up, ..))) {
                self.commit_pending_dismissal(combined, time_ns);
            } else if let Some((_, capture)) = self.touch_contacts.get_mut(&record.slot) {
                capture.target = CaptureTarget::PopupDismissal;
                capture.deferred = combined;
            }
            return;
        }
        if let Some((_, capture)) = self.touch_contacts.get_mut(&record.slot) {
            capture.target = CaptureTarget::Content;
            capture.deferred = combined.clone();
        }
        self.replay_pending_to_content(CaptureTarget::Content, &record, content);
        if let Some((phase, capture, scale, time)) = end {
            if phase == PointerPhase::Up {
                self.commit_pending_dismissal(combined, time_ns);
            }
            self.deliver_touch(CaptureTarget::Content, record.id, phase, capture.pos, scale, None, None, time, PalmTouch::NONE, content);
        }
    }

    fn resolve_pending_edge_on_move(&mut self, slot: i32, pos: [f32; 2], scale: f32, time: InputTimestamp, content: &mut Vec<ContentTouch>) {
        let Some(pending) = self.pending_edge.as_ref().filter(|p| p.record.slot == slot) else { return };
        if !self.pending_edge_is_live(pending) {
            let pending = self.pending_edge.take().unwrap();
            self.retire_stale_pending_edge(pending);
            return;
        }
        let elapsed = time.event_ns.saturating_sub(pending.record.down_time.event_ns);
        let held = elapsed >= pending.candidate.hold_ns;
        let decision = Self::pending_edge_decision(&pending.candidate, [pos[0] - pending.record.down_pos[0], pos[1] - pending.record.down_pos[1]]);
        if decision == Some(true) && !held && pending.presentation.is_some() {
            let pending = self.pending_edge.take().unwrap();
            self.set_slot_target(slot, CaptureTarget::Ui);
            self.claim_pending_edge(pending, pos, time);
            return;
        }
        let can_reach_content = Self::pending_edge_can_reach_content(pending);
        let declined = decision == Some(false)
            || (held && (can_reach_content || decision == Some(true) || ctk::GestureAxis::motion(pending.record.down_pos, pos, pending.candidate.touch_slop).is_some()));
        if !declined {
            let pending = self.pending_edge.as_mut().unwrap();
            pending.record.record_move(pos, time, can_reach_content);
            Self::prune_consuming_pending_edge(pending, time.event_ns);
            return;
        }
        let pending = self.pending_edge.take().unwrap();
        let Some((_, capture)) = self.touch_contacts.get(&slot).cloned() else { return };
        self.finish_pending_content(pending.record, pending.plan, Some((PointerPhase::Move, capture, scale, time)), time.event_ns, content);
    }

    fn resolve_pending_edge_on_end(&mut self, slot: i32, capture: ContactCapture, phase: PointerPhase, scale: f32, time: InputTimestamp, content: &mut Vec<ContentTouch>) {
        let Some(pending) = self.pending_edge.as_ref().filter(|p| p.record.slot == slot) else { return };
        if phase != PointerPhase::Up {
            self.pending_edge = None;
            return;
        }
        if !self.pending_edge_is_live(pending) {
            let pending = self.pending_edge.take().unwrap();
            let combined = match pending.plan {
                Some(p) => capture.deferred.with_surfaces(p.touch.surface_up),
                None => capture.deferred,
            };
            self.commit_pending_dismissal(combined, time.event_ns);
            return;
        }
        let held = time.event_ns.saturating_sub(pending.record.down_time.event_ns) >= pending.candidate.hold_ns;
        let delta = [capture.pos[0] - pending.record.down_pos[0], capture.pos[1] - pending.record.down_pos[1]];
        if !held && pending.presentation.is_some() && Self::pending_edge_decision(&pending.candidate, delta) == Some(true) {
            let pending = self.pending_edge.take().unwrap();
            let id = pending.record.id;
            self.claim_pending_edge(pending, capture.pos, time);
            self.commit_pending_dismissal(capture.deferred, time.event_ns);
            self.deliver_ui_pointer(PointerPhase::Up, PointerSource::Touch { id }, capture.pos, KeyModifiers::default(), None, None, time.event_ns);
            return;
        }
        let pending = self.pending_edge.take().unwrap();
        self.finish_pending_content(pending.record, pending.plan, Some((PointerPhase::Up, capture, scale, time)), time.event_ns, content);
    }

    fn resolve_pending_dismiss_on_move(&mut self, slot: i32, pos: [f32; 2], time: InputTimestamp) {
        if self.pending_dismiss.as_ref().is_none_or(|p| p.record.slot != slot) { return; }
        if !self.expire_stale_pending_dismiss(None) { return; }
        let pending = self.pending_dismiss.as_ref().unwrap();
        if ctk::GestureAxis::motion(pending.record.down_pos, pos, pending.touch_slop).is_some() {
            let pending = self.pending_dismiss.take().unwrap();
            if let Some((_, capture)) = self.touch_contacts.get_mut(&slot) {
                capture.target = CaptureTarget::PopupDismissal;
                capture.deferred = std::mem::take(&mut capture.deferred)
                    .with_surfaces(pending.plan.surface_up);
            }
        } else {
            self.pending_dismiss.as_mut().unwrap().record.record_move(pos, time, false);
        }
    }

    fn resolve_pending_dismiss_on_end(&mut self, slot: i32, phase: PointerPhase, time: InputTimestamp, deferred: PendingDismissal) {
        if self.pending_dismiss.as_ref().is_none_or(|p| p.record.slot != slot) { return; }
        let live = phase == PointerPhase::Up && self.expire_stale_pending_dismiss(Some(slot));
        let pending = self.pending_dismiss.take();
        if let Some(p) = pending.filter(|_| live) {
            self.commit_pending_dismissal(deferred.with_surfaces(p.plan.surface_up), time.event_ns);
        }
    }

    fn tick_pending(&mut self, time_ns: u64, emit: &mut impl FnMut(RouterAction)) {
        if self.pending_pen_button_leave.is_some_and(|(_, due_ns)| time_ns >= due_ns) {
            self.cancel_pen_side_button([0.0, 0.0], time_ns);
        }
        if self.pending_edge.is_some() || self.pending_dismiss.is_some() {
            self.flush_touch_up_to(time_ns, emit);
        }
        let _ = self.expire_stale_pending_dismiss(None);
        let Some(pending) = self.pending_edge.as_ref() else { return };
        if !self.pending_edge_is_live(pending) {
            let pending = self.pending_edge.take().unwrap();
            self.retire_stale_pending_edge(pending);
            return;
        }
        if !Self::pending_edge_can_reach_content(pending) {
            Self::prune_consuming_pending_edge(self.pending_edge.as_mut().unwrap(), time_ns);
            return;
        }
        if time_ns.saturating_sub(pending.record.down_time.event_ns) < pending.candidate.hold_ns {
            return;
        }
        let pending = self.pending_edge.take().unwrap();
        let mut content = Vec::new();
        self.finish_pending_content(pending.record, pending.plan, None, time_ns, &mut content);
        if !content.is_empty() { emit(RouterAction::ContentTouch(content)); }
    }

    fn handle_second_touch_for_pending(&mut self, new_slot: i32, new_is_content: bool, time: InputTimestamp, content: &mut Vec<ContentTouch>) -> Option<CaptureTarget> {
        let (record, plan) = if let Some(p) = self.pending_edge.as_ref() {
            if !self.pending_edge_is_live(p) {
                let p = self.pending_edge.take().unwrap();
                if p.record.slot != new_slot {
                    self.retire_stale_pending_edge(p);
                }
                return None;
            }
            let p = self.pending_edge.take().unwrap();
            (p.record, p.plan)
        } else {
            if !self.expire_stale_pending_dismiss(Some(new_slot)) {
                return None;
            }
            let p = self.pending_dismiss.take()?;
            let wrapped = ctk_scene::CanvasSurfacePlan { touch: p.plan, ..Default::default() };
            (p.record, Some(wrapped))
        };
        if record.slot == new_slot { return None; }
        if new_is_content && record.chord_eligible(time.event_ns) {
            let target = if plan.as_ref().is_some_and(|p| p.touch.blocks_canvas) { CaptureTarget::ContentNav } else { CaptureTarget::Content };
            self.set_slot_target(record.slot, target);
            self.replay_pending_to_content(target, &record, content);
            return Some(target);
        }
        if !new_is_content {
            if let Some((_, capture)) = self.touch_contacts.get_mut(&record.slot) {
                capture.target = CaptureTarget::PopupDismissal;
            }
            return None;
        }
        self.finish_pending_content(record, plan, None, time.event_ns, content);
        None
    }

    fn route_touch(
        &mut self,
        contact: TouchInput,
        snapshot: Option<&Arc<crate::state::PresentedHitSnapshot>>,
        scale: f32,
        palm_cancel: bool,
        content: &mut Vec<ContentTouch>,
        emit: &mut impl FnMut(RouterAction),
    ) {
        let TouchInput { slot, phase, position_logical, press_grant, time } = contact;
        match (phase, position_logical.filter(|[x, y]| x.is_finite() && y.is_finite())) {
            (PointerPhase::Down, Some(pos)) => {
                if self.pending_pen_button_leave.is_some() {
                    self.cancel_pen_side_button([0.0, 0.0], time.event_ns);
                }
                let contact_id = self.next_touch_id;
                self.next_touch_id += 1;
                if !self.hits_ready(snapshot) {
                    self.replace_touch_contact(slot, (contact_id, ContactCapture::new(pos, CaptureTarget::Suppressed)), scale, time, content);
                    return;
                }
                self.stop_canvas_scroll(emit);
                self.sync_palm();
                let preserve_mouse = self.pointer_capture.is_some();
                let pen_on_content = self.has_content_pen_capture();
                let pen_on_adjustment = !self.arbiter.controls_ignored() && self.has_ui_adjustment_pen_capture();
                let other_adjustment = self.has_adjustment_capture(Some(slot), false, None);
                let route = self.classify_press(snapshot, PressQuery {
                    pos, kind: ctk_scene::HitPointerKind::Touch, allow_dismiss: !preserve_mouse,
                    primary: true, controls_ignored: self.arbiter.controls_ignored(),
                    other_adjustment: other_adjustment || pen_on_content,
                    pen_tilt: None,
                });
                let allow_with_pen = !self.arbiter.controls_ignored()
                    && (pen_on_content || pen_on_adjustment)
                    && matches!(route, PressRoute::Ui { adjustment: true, .. });
                let geometry = self.shared.shell.layout.load().palm_geometry();
                if self.arbiter.admit_touch_with(contact_id, PointerPhase::Down, Some(pos), geometry, TouchRisk::AlwaysAllowFinger, allow_with_pen) == TouchDecision::Suppress {
                    self.release_route_pin(route);
                    self.replace_touch_contact(slot, (contact_id, ContactCapture::new(pos, CaptureTarget::Suppressed)), scale, time, content);
                    return;
                }
                let exclusive_touch_held = self.touch_contacts.iter().any(|(&existing, (_, c))| existing != slot && c.target == CaptureTarget::ExclusiveUi);
                if exclusive_touch_held {
                    self.release_route_pin(route);
                    self.replace_touch_contact(slot, (contact_id, ContactCapture::new(pos, CaptureTarget::Swallowed)), scale, time, content);
                    return;
                }
                let wait_for_slop = pen_on_content && allow_with_pen && self.arbiter.pen_active();
                let paired_control = pen_on_adjustment && allow_with_pen && self.arbiter.pen_active();
                if !wait_for_slop {
                    self.second_tap.note_press(PointerSource::Touch { id: contact_id }, pos, time.event_ns, &route, &self.shared.shell.layout.load());
                }
                if matches!(route, PressRoute::Ignored) {
                    self.arbiter.suppress_touch(contact_id);
                    self.replace_touch_contact(slot, (contact_id, ContactCapture::new(pos, CaptureTarget::Suppressed)), scale, time, content);
                    return;
                }
                if self.edge_back_contact.is_some() {
                    self.release_edge_back_for_second_touch(slot, time, content);
                }
                let new_is_content = matches!(route, PressRoute::Content { .. });
                let joined_target = self.handle_second_touch_for_pending(slot, new_is_content, time, content);
                if !preserve_mouse {
                    self.withdraw_content_hover(emit);
                    self.shared.shell.remember_hover(None);
                }
                self.content_touch_candidate = None;
                let single = !self.touch_contacts.values().any(|(_, c)| c.target != CaptureTarget::Suppressed)
                    && self.pointer_capture.is_none()
                    && !self.pen_captures.values().any(|c| !c.target.is_ignored())
                    && !self.arbiter.pen_active();
                let content_nav_active = self.touch_contacts.iter().any(|(&s, (_, c))| s != slot && c.target == CaptureTarget::ContentNav);
                let mut touch_palm = PalmTouch::NONE;
                let (mut target, presentation, edge_back_cfg, deferred, dismiss_surfaces) = match route {
                    PressRoute::Ignored => return,
                    PressRoute::Menu { generation, rows_id, row, controls_ignored } => {
                        let target = CaptureTarget::Menu { generation, rows_id, row };
                        touch_palm.controls_ignored = controls_ignored;
                        self.replace_touch_contact(slot, (contact_id, ContactCapture::new(pos, target)), scale, time, content);
                        self.deliver_touch(target, contact_id, phase, pos, scale, None, None, time, touch_palm, content);
                        return;
                    }
                    PressRoute::Dismiss { popups_down, popups_up, .. } => {
                        self.apply_surface_dismissal(popups_down, time.event_ns);
                        let deferred = PendingDismissal::default().with_popups(popups_up);
                        self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, CaptureTarget::PopupDismissal, deferred)), scale, time, content);
                        return;
                    }
                    PressRoute::Ui { presentation, popup_down, popup_up, popup_state, exclusive, adjustment, surface } => {
                        if adjustment && (other_adjustment || pen_on_content) { self.clear_adjustment_popup_dismissals(); }
                        self.apply_surface_dismissal(popup_down, time.event_ns);
                        let target = if exclusive { CaptureTarget::ExclusiveUi } else { CaptureTarget::Ui };
                        let deferred = PendingDismissal::default().with_popups(popup_up);
                        let slop = presentation.regions.touch_slop();
                        touch_palm.wait_for_slop = wait_for_slop;
                        touch_palm.paired_control = paired_control;
                        self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, target, deferred).with_adjustment(adjustment, slop, surface)), scale, time, content);
                        self.deliver_ui_pointer_with(
                            PointerPhase::Down, PointerSource::Touch { id: contact_id }, pos, KeyModifiers::default(),
                            press_grant, Some(presentation), popup_state, time.event_ns, false, touch_palm,
                        );
                        return;
                    }
                    PressRoute::Content { presentation, edge_candidate, canvas_plan } => {
                        let popup_down = canvas_plan.as_ref().map_or_else(Arc::default, |p| Arc::clone(&p.touch.popup_down));
                        let popup_up = canvas_plan.as_ref().map_or_else(Arc::default, |p| Arc::clone(&p.touch.popup_up));
                        let popup_only = PendingDismissal::default().with_popups(popup_up);
                        let touch_down = canvas_plan.as_ref().map_or_else(Arc::default, |p| Arc::clone(&p.touch.surface_down));
                        let blocks_or_nav = canvas_plan.as_ref().is_some_and(|p| p.touch.blocks_canvas)
                            || joined_target == Some(CaptureTarget::ContentNav)
                            || content_nav_active;
                        let pass_down = if blocks_or_nav {
                            self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&popup_down, &touch_down), time.event_ns);
                            Arc::default()
                        } else {
                            self.apply_surface_dismissal(popup_down, time.event_ns);
                            self.resolve_pass_through_down(&presentation, touch_down)
                        };
                        if let Some(joined) = joined_target {
                            (joined, None, None, popup_only, pass_down)
                        } else if content_nav_active {
                            (CaptureTarget::ContentNav, None, None, popup_only, Arc::default())
                        } else {
                            if single && let Some((candidate, pinned)) = edge_candidate {
                                self.pending_edge = Some(PendingEdgeContact {
                                    record: PendingTouchRecord::new(slot, contact_id, pos, time, scale, pass_down),
                                    presentation: Some(pinned),
                                    candidate,
                                    plan: canvas_plan.map(|p| *p),
                                });
                                self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, CaptureTarget::PendingEdge, popup_only)), scale, time, content);
                                return;
                            }
                            let mut deferred = popup_only;
                            if let Some(plan) = canvas_plan {
                                if !plan.touch.blocks_canvas {
                                    let multi_content = self.touch_contacts.iter().any(|(&s, (_, c))| s != slot && c.target == CaptureTarget::Content);
                                    if multi_content {
                                        for (&s, (_, c)) in self.touch_contacts.iter_mut() {
                                            if s != slot && c.target == CaptureTarget::Content {
                                                c.deferred.surfaces = Arc::default();
                                            }
                                        }
                                    } else {
                                        deferred = deferred.with_surfaces(plan.touch.surface_up);
                                    }
                                } else if plan.touch.pending_touch_chord && single {
                                    self.pending_dismiss = Some(PendingDismissContact {
                                        record: PendingTouchRecord::new(slot, contact_id, pos, time, scale, Arc::default()),
                                        plan: plan.touch,
                                        touch_slop: presentation.regions.touch_slop(),
                                    });
                                    self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, CaptureTarget::PendingDismiss, deferred)), scale, time, content);
                                    return;
                                } else {
                                    let deferred = deferred.with_surfaces(plan.touch.surface_up);
                                    self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, CaptureTarget::PopupDismissal, deferred)), scale, time, content);
                                    return;
                                }
                            }
                            let revision = presentation.content_gesture.as_ref().filter(|_| single && !self.arbiter.controls_ignored()).and_then(|region| region.content_revision(pos));
                            let edge_back = single.then(|| {
                                let cfg = presentation.editor_edge_back.as_ref()?;
                                let viewport = presentation.viewport.map_or_else(
                                    || self.shared.shell.layout.load().logical_size().map(|n| n as f32),
                                    |size| [size.width, size.height],
                                );
                                Some((cfg.clone(), viewport))
                            }).flatten();
                            self.content_touch_candidate = revision.map(|revision| (contact_id, revision));
                            (CaptureTarget::Content, None, edge_back, deferred, pass_down)
                        }
                    }
                };
                if target == CaptureTarget::Content
                    && let Some((cfg, viewport)) = edge_back_cfg
                    && self.try_arm_edge_back(slot, contact_id, pos, scale, time, cfg, viewport, Arc::clone(&dismiss_surfaces))
                {
                    target = CaptureTarget::EdgeBack;
                }
                self.replace_touch_contact(slot, (contact_id, ContactCapture::with_deferred(pos, target, deferred)), scale, time, content);
                self.deliver_touch_full(
                    target, contact_id, PointerPhase::Down, pos, scale, press_grant, presentation, time, touch_palm,
                    TouchCancelReason::Rollback, dismiss_surfaces, content,
                );
            }
            (PointerPhase::Move, Some(pos)) => {
                let Some((contact_id, capture)) = self.touch_contacts.get_mut(&slot)
                else {
                    return;
                };
                capture.pos = pos;
                if capture.adjustment && !capture.moved
                    && ctk::GestureAxis::motion(capture.origin, pos, capture.slop).is_some()
                {
                    capture.moved = true;
                }
                let (id, target) = (*contact_id, capture.target);
                if target.is_ignored() {
                    return;
                }
                if target == CaptureTarget::EdgeBack {
                    let _ = self.advance_edge_back(slot, id, PointerPhase::Move, pos, scale, time, content);
                    return;
                }
                if target == CaptureTarget::PendingEdge {
                    self.resolve_pending_edge_on_move(slot, pos, scale, time, content);
                    return;
                }
                if target == CaptureTarget::PendingDismiss {
                    self.resolve_pending_dismiss_on_move(slot, pos, time);
                    return;
                }
                self.deliver_touch(
                    target,
                    id,
                    PointerPhase::Move,
                    pos,
                    scale,
                    None,
                    None,
                    time,
                    PalmTouch::NONE,
                    content,
                );
            }
            (PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave, position) => {
                let Some((contact_id, mut capture)) = self.touch_contacts.remove(&slot)
                else {
                    return;
                };
                let pos = if phase == PointerPhase::Cancel {
                    capture.pos
                } else {
                    position.unwrap_or(capture.pos)
                };
                self.retire_touch_in_arbiter(contact_id, phase, Some(pos));
                if capture.target.is_ignored() {
                    return;
                }
                capture.pos = pos;
                if capture.target == CaptureTarget::EdgeBack {
                    let fell_through = self.advance_edge_back(slot, contact_id, phase, capture.pos, scale, time, content);
                    if phase == PointerPhase::Up && fell_through {
                        self.commit_pending_dismissal(capture.deferred, time.event_ns);
                    }
                    self.content_touch_candidate = None;
                    return;
                }
                if capture.target == CaptureTarget::PendingEdge {
                    self.resolve_pending_edge_on_end(slot, capture, phase, scale, time, content);
                    return;
                }
                if capture.target == CaptureTarget::PendingDismiss {
                    self.resolve_pending_dismiss_on_end(slot, phase, time, capture.deferred);
                    return;
                }
                if phase == PointerPhase::Up {
                    self.commit_pending_dismissal(capture.deferred, time.event_ns);
                }
                let reason = if phase == PointerPhase::Cancel {
                    if palm_cancel {
                        self.content_pair.poison_palm(contact_id);
                        TouchCancelReason::Rollback
                    } else if matches!(capture.target, CaptureTarget::Content | CaptureTarget::ContentNav)
                        && self.content_pair.cancel_keeps_view(contact_id)
                    {
                        TouchCancelReason::KeepView
                    } else {
                        TouchCancelReason::Rollback
                    }
                } else {
                    TouchCancelReason::Rollback
                };
                self.deliver_touch_with_reason(
                    capture.target, contact_id, phase, capture.pos, scale, None, None, time, PalmTouch::NONE, reason, content,
                );
                self.content_touch_candidate = None;
            }
            _ => {}
        }
    }

    pub fn handle(&mut self, input: RouterInput, emit: impl FnMut(RouterAction)) {
        self.handle_pinned(input, None, emit);
    }

    pub fn handle_pinned(
        &mut self,
        input: RouterInput,
        presentation: Option<&Arc<PresentedHitSnapshot>>,
        mut emit: impl FnMut(RouterAction),
    ) {
        match input {
            RouterInput::TouchSample { scale, contact } => {
                let snapshot = (contact.phase == PointerPhase::Down).then(|| PinnedPresentation::pin(&self.shared));
                self.pending_touch.push(PendingTouchSample { scale, contact, snapshot });
            }
            RouterInput::TouchFrame => self.route(emit, |router, mut emit| router.flush_touch(&mut emit)),
            RouterInput::TouchCancelAll { .. } => self.route(emit, |router, emit| router.dispatch(input, None, emit)),
            RouterInput::Tick { time_ns } => {
                self.route(&mut emit, |router, mut emit| router.tick_pending(time_ns, &mut emit));
                if self.second_tap.deadline_ns().is_some_and(|due| time_ns >= due) { self.second_tap.deliver(&mut emit); }
            }
            input => self.route(emit, |router, emit| router.dispatch(input, presentation, emit)),
        }
    }

    fn release_unheld_button(
        &mut self,
        buttons: Option<MouseButtons>,
        scale: f32,
        modifiers: KeyModifiers,
        time: InputTimestamp,
        emit: &mut dyn FnMut(RouterAction),
    ) {
        if let (Some((_, held)), Some(buttons)) = (self.pointer_capture, buttons)
            && !buttons.holds(held)
        {
            self.dispatch(RouterInput::PointerButton { button: held, pressed: false, scale, modifiers, press_grant: None, time }, None, emit);
        }
    }

    fn flush_touch(&mut self, emit: &mut dyn FnMut(RouterAction)) {
        self.flush_touch_up_to(u64::MAX, emit);
    }

    fn flush_touch_up_to(&mut self, max_event_ns: u64, emit: &mut (impl FnMut(RouterAction) + ?Sized)) {
        if !self.pending_touch.iter().any(|sample| sample.contact.time.event_ns <= max_event_ns) {
            return;
        }
        let mut samples = Vec::new();
        let mut later = Vec::new();
        for sample in std::mem::take(&mut self.pending_touch) {
            if sample.contact.time.event_ns <= max_event_ns {
                samples.push(sample);
            } else {
                later.push(sample);
            }
        }
        self.pending_touch = later;
        samples.sort_by_key(|sample| sample.contact.time.event_ns);
        let mut content = Vec::new();
        for sample in samples {
            let snapshot = sample.snapshot.as_ref().map(PinnedPresentation::snapshot);
            self.route_touch(sample.contact, snapshot, sample.scale, false, &mut content, &mut |action| emit(action));
        }
        if !content.is_empty() {
            emit(RouterAction::ContentTouch(content));
        }
    }

    fn route_touch_batch(
        &mut self,
        scale: f32,
        contacts: Vec<TouchInput>,
        palm_cancel: bool,
        snapshot: Option<&Arc<crate::state::PresentedHitSnapshot>>,
        emit: &mut impl FnMut(RouterAction),
    ) {
        self.flush_touch(emit);
        let mut content = Vec::new();
        for contact in contacts {
            self.route_touch(contact, snapshot, scale, palm_cancel, &mut content, emit);
        }
        if !content.is_empty() {
            emit(RouterAction::ContentTouch(content));
        }
    }

    fn dispatch(
        &mut self,
        input: RouterInput,
        pinned: Option<&Arc<PresentedHitSnapshot>>,
        mut emit: impl FnMut(RouterAction),
    ) {
        match input {
            RouterInput::Contact(contact) => self.route_contact(contact, pinned, &mut emit),
            RouterInput::ContactLeave { contact, time_ns } => self.pen_leave(contact, time_ns, false, &mut emit),
            RouterInput::ContactHoverExit { contact, time_ns } => self.pen_leave(contact, time_ns, true, &mut emit),
            RouterInput::PointerEnter { position_logical, scale, modifiers, time } => {
                self.dispatch(RouterInput::PointerMove { buttons: None, position_logical, scale, modifiers, time }, pinned, emit);
            }
            RouterInput::PointerMove {
                buttons,
                position_logical,
                scale,
                modifiers,
                time,
            } => {
                self.release_unheld_button(buttons, scale, modifiers, time, &mut emit);
                self.pointer_logical = position_logical;
                *self.shared.telemetry.observed_pointer.lock().unwrap() = Some(position_logical);
                if let Some((CaptureTarget::Menu { generation, .. }, _)) = self.pointer_capture {
                    if self.active_menu().is_some_and(|(m, _)| m.generation == generation) {
                        self.menu_hover(generation, position_logical, modifiers, &mut emit);
                    }
                    return;
                }
                if matches!(self.pointer_capture, Some((CaptureTarget::PopupDismissal | CaptureTarget::Swallowed, _))) {
                    return;
                }
                self.flush_touch(&mut emit);
                if matches!(self.pointer_capture, Some((CaptureTarget::Ui, _))) {
                    self.remember_hover(position_logical, PointerSource::Mouse { button: MouseButton::Primary }, modifiers);
                }
                match self.pointer_capture {
                    Some((CaptureTarget::Ui, button)) => {
                        self.deliver_ui_pointer(
                            PointerPhase::Move,
                            PointerSource::Mouse { button },
                            position_logical,
                            modifiers,
                            None,
                            None,
                            time.event_ns,
                        );
                    }
                    Some((CaptureTarget::Content, button)) => emit(RouterAction::ContentPointer {
                        id: 1,
                        phase: PointerPhase::Move,
                        button,
                        position_physical: Point::<WindowLogical>::from_array(position_logical)
                            .to_physical(OutputScale::new(scale))
                            .to_array(),
                        time,
                        dismiss_surfaces: Arc::default(),
                    }),
                    Some((CaptureTarget::ExclusiveUi | CaptureTarget::ContentNav | CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss | CaptureTarget::Menu { .. } | CaptureTarget::PopupDismissal | CaptureTarget::Suppressed | CaptureTarget::Swallowed, _)) => {}
                    None => self.route_idle_hover(position_logical, scale, modifiers, time, &mut emit),
                }
            }
            RouterInput::PointerCancel { scale, time } => {
                if let Some(capture) = self.pointer_capture.take() {
                    self.finish_pointer(capture, PointerPhase::Cancel, false, scale, KeyModifiers::default(), time, &mut emit);
                }
                self.end_active_pinch(time.event_ns, &mut emit);
            }
            RouterInput::PointerLeave { scale, time_ns } => {
                if let Some(capture) = self.pointer_capture.take() {
                    self.finish_pointer(capture, PointerPhase::Cancel, true, scale, KeyModifiers::default(), InputTimestamp::same(time_ns), &mut emit);
                }
                self.shared.shell.clear_hover_source(PointerSource::Mouse { button: MouseButton::Primary });
                self.pointer_over_chrome = false;
                self.ui_tx.send(ShellUiMsg::PointerHover {
                    position_logical: None,
                    source: Some(MOUSE_HOVER),
                    modifiers: KeyModifiers::default(),
                    input_ns: time_ns,
                });
                self.leave_content_source(MOUSE_HOVER, &mut emit);
            }
            RouterInput::PointerButton {
                button,
                pressed,
                scale,
                modifiers,
                press_grant,
                time,
            } => {
                if pressed && self.hits_ready(pinned) { self.stop_canvas_scroll(&mut emit); }
                if let Some((active_target, active_button)) = self.pointer_capture
                    && pressed && button == active_button {
                    self.pointer_capture = None;
                    self.finish_pointer((active_target, button), PointerPhase::Cancel, false, scale, modifiers, time, &mut emit);
                }
                if let Some((active_target, active_button)) = self.pointer_capture {
                    if pressed || button != active_button {
                        return;
                    }
                    self.flush_touch(&mut emit);
                    self.pointer_capture = None;
                    let pos = self.pointer_logical;
                    if matches!(active_target, CaptureTarget::Ui | CaptureTarget::Content) {
                        self.remember_hover(pos, PointerSource::Mouse { button }, modifiers);
                    }
                    self.finish_pointer((active_target, button), PointerPhase::Up, false, scale, modifiers, time, &mut emit);
                    match active_target {
                        CaptureTarget::Content => {
                            self.content_hover = Some(MOUSE_HOVER);
                            if self.hits_ui(pos, ctk_scene::HitPointerKind::Mouse) {
                                self.withdraw_content_hover(&mut emit);
                                self.pointer_over_chrome = true;
                                self.ui_tx.send(ShellUiMsg::PointerHover {
                                    position_logical: Some(pos), source: Some(MOUSE_HOVER), modifiers, input_ns: time.event_ns,
                                });
                            }
                        }
                        CaptureTarget::PopupDismissal | CaptureTarget::Menu { .. } => {
                            self.route_idle_hover(pos, scale, modifiers, time, &mut emit);
                        }
                        _ => {}
                    }
                    return;
                }
                if !pressed {
                    return;
                }
                if !self.hits_ready(pinned) {
                    self.pointer_capture = Some((CaptureTarget::Swallowed, button));
                    return;
                }
                self.flush_touch(&mut emit);
                self.content_touch_candidate = None;
                self.shared.shell.remember_hover(None);
                let pos = self.pointer_logical;
                let other_adjustment = button == MouseButton::Primary && self.has_adjustment_capture(None, true, None);
                let route = self.classify_press(pinned, PressQuery { pos, kind: ctk_scene::HitPointerKind::Mouse, allow_dismiss: true, primary: button == MouseButton::Primary, controls_ignored: false, other_adjustment, pen_tilt: None });
                if button == MouseButton::Primary {
                    self.second_tap.note_press(PointerSource::Mouse { button }, pos, time.event_ns, &route, &self.shared.shell.layout.load());
                }
                let (target, adjustment, presentation, popup_state, dismiss_surfaces) = match route {
                    PressRoute::Ignored => return,
                    PressRoute::Menu { generation, rows_id, row, .. } => {
                        self.withdraw_content_hover(&mut emit);
                        if button == MouseButton::Primary {
                            self.pointer_capture = Some((CaptureTarget::Menu { generation, rows_id, row }, button));
                            self.send_menu_click(generation, rows_id, row, PointerSource::Mouse { button }, pos, time.event_ns);
                        } else {
                            self.pointer_capture = Some((CaptureTarget::PopupDismissal, button));
                        }
                        return;
                    }
                    PressRoute::Dismiss { popups_down, popups_up, .. } => {
                        let ids = ctk_scene::merge_surface_ids(&popups_down, &popups_up);
                        self.apply_surface_dismissal(ids, time.event_ns);
                        self.withdraw_content_hover(&mut emit);
                        self.pointer_capture = Some((CaptureTarget::PopupDismissal, button));
                        return;
                    }
                    PressRoute::Ui { presentation, popup_down, popup_state, adjustment, .. } => {
                        if adjustment && other_adjustment { self.clear_adjustment_popup_dismissals(); }
                        self.apply_surface_dismissal(popup_down, time.event_ns);
                        (CaptureTarget::Ui, adjustment, Some(presentation), popup_state, Arc::default())
                    }
                    PressRoute::Content { presentation, canvas_plan, .. } => {
                        let dismiss = if let Some(plan) = canvas_plan {
                            if plan.mouse.blocks_canvas {
                                let ids = ctk_scene::merge_surface_ids(&plan.mouse.popup_down, &plan.mouse.surface_down);
                                self.apply_surface_dismissal(ids, time.event_ns);
                                self.withdraw_content_hover(&mut emit);
                                self.pointer_capture = Some((CaptureTarget::PopupDismissal, button));
                                return;
                            }
                            self.apply_surface_dismissal(plan.mouse.popup_down, time.event_ns);
                            self.resolve_pass_through_down(&presentation, plan.mouse.surface_down)
                        } else {
                            Arc::default()
                        };
                        (CaptureTarget::Content, false, None, ctk_scene::PopupPressState::NONE, dismiss)
                    }
                };
                self.pointer_capture = Some((target, button));
                self.pointer_adjustment = target == CaptureTarget::Ui && adjustment;
                match target {
                    CaptureTarget::Ui => {
                        self.withdraw_content_hover(&mut emit);
                        self.pointer_over_chrome = true;
                        self.remember_hover(pos, PointerSource::Mouse { button }, modifiers);
                        self.deliver_ui_pointer_with(
                            PointerPhase::Down, PointerSource::Mouse { button }, pos,
                            modifiers, press_grant, presentation, popup_state, time.event_ns, false, PalmTouch::NONE,
                        );
                    }
                    CaptureTarget::Content => {
                        self.content_hover = None;
                        if self.pointer_over_chrome {
                            self.pointer_over_chrome = false;
                            self.ui_tx.send(ShellUiMsg::PointerHover {
                                position_logical: None, source: Some(MOUSE_HOVER), modifiers, input_ns: time.event_ns,
                            });
                        }
                        emit(RouterAction::ContentPointer {
                            id: 1,
                            phase: PointerPhase::Down,
                            button,
                            position_physical: Point::<WindowLogical>::from_array(pos)
                                .to_physical(OutputScale::new(scale))
                                .to_array(),
                            time,
                            dismiss_surfaces,
                        });
                    }
                    CaptureTarget::ExclusiveUi | CaptureTarget::ContentNav | CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss | CaptureTarget::Menu { .. } | CaptureTarget::PopupDismissal | CaptureTarget::Suppressed | CaptureTarget::Swallowed => {}
                }
            }
            RouterInput::Scroll {
                position_logical, scale,
                motion,
                modifiers,
                time_ns,
            } => {
                if !self.hits_ready(None) { return; }
                let pos = position_logical.unwrap_or(self.pointer_logical);
                let delta_logical = motion.ui_delta_logical(None);
                if let Some((menu, curve)) = self.active_menu() {
                    self.stop_canvas_scroll(&mut emit);
                    if let Some(pane) = menu.hit_pane(pos, curve)
                        && delta_logical[1].is_finite()
                        && delta_logical[1] != 0.0
                    {
                        self.flush_touch(&mut emit);
                        self.note_ui_input(time_ns);
                        self.ui_tx.send(ShellUiMsg::MenuGesture {
                            generation: menu.generation,
                            rows_id: pane.rows_id,
                            gesture: PopupGesture::Scroll { pos, delta_y: delta_logical[1] },
                            input_ns: time_ns,
                        });
                    }
                    return;
                }
                self.flush_touch(&mut emit);
                let (gesture, fresh) = self.scroll_stream.classify(motion, time_ns);
                let to_content = !self.pointer_captured_by_ui();
                let content = ContentScroll {
                    position_physical: Point::<WindowLogical>::from_array(pos).to_physical(OutputScale::new(scale)).to_array(),
                    delta: motion.delta, gesture, modifiers, time_ns,
                };
                let continues_canvas = self.canvas_scroll_active
                    && to_content
                    && gesture != ctk::ScrollGesture::Detent
                    && (!fresh || matches!(gesture, ctk::ScrollGesture::Momentum | ctk::ScrollGesture::Lift(_) | ctk::ScrollGesture::End));
                if continues_canvas {
                    self.emit_canvas_scroll(content, &mut emit);
                    return;
                }
                if delta_logical[0].abs() <= 1e-4 && delta_logical[1].abs() <= 1e-4 {
                    if to_content && !self.hits_ui(pos, ctk_scene::HitPointerKind::Mouse) { self.emit_canvas_scroll(content, &mut emit); return; }
                    if gesture == ctk::ScrollGesture::Detent { self.stop_canvas_scroll(&mut emit); return; }
                }
                let Some(presentation) = self.shared.ui.pin_presented_scene_at_for(pos, false) else {
                    if to_content { self.emit_canvas_scroll(content, &mut emit); } else { self.stop_canvas_scroll(&mut emit); }
                    return;
                };
                self.stop_canvas_scroll(&mut emit);
                let scene_seq = presentation.scene_seq;
                self.note_ui_input(time_ns);
                let input_seq = self.shared.shell.alloc_input_seq();
                let delta_logical = motion.ui_delta_logical(self.shared.ui.direct_scrolls.lock().unwrap().page_at(scene_seq, pos));
                {
                    let direct = self
                        .shared
                        .ui
                        .direct_scrolls
                        .lock()
                        .unwrap()
                        .apply_axis(scene_seq, pos, delta_logical, input_seq, gesture != ctk::ScrollGesture::Detent);
                    if let Some((scene_seq, key, id, offset_y)) = direct {
                        let _ = self.comp_tx.send(CompMsg::CancelScrollFling(key));
                        let _ = self.comp_tx.send(CompMsg::ScrollTo {
                            scene_seq,
                            id,
                            offset_y,
                            input_ns: time_ns,
                            input_seq,
                        });
                    }
                }
                self.ui_tx.send(ShellUiMsg::Scroll {
                    presentation: Some(presentation),
                    position_logical: pos,
                    delta_logical,
                    gesture,
                    modifiers,
                    input_ns: time_ns,
                    input_seq,
                });
            }
            RouterInput::Touch { scale, contacts } => {
                self.route_touch_batch(scale, contacts, false, pinned, &mut emit);
            }
            RouterInput::TouchPalmCancel { scale, contacts } => {
                self.route_touch_batch(scale, contacts, true, pinned, &mut emit);
            }
            RouterInput::TouchSample { .. } | RouterInput::TouchFrame | RouterInput::Tick { .. } => {}
            RouterInput::TouchCancelAll { scale, time } => {
                let pending = std::mem::take(&mut self.pending_touch);
                self.retire_buffered_touch_terminals(pending, false);
                let mut content = Vec::new();
                self.arbiter.reset_touches();
                self.pending_edge = None;
                self.pending_dismiss = None;
                let drained: Vec<_> = self.touch_contacts.drain().collect();
                for (_, (contact_id, ContactCapture { pos, target, .. })) in drained {
                    if target == CaptureTarget::EdgeBack {
                        self.cancel_edge_back(time.event_ns);
                    } else if !target.is_ignored() && !matches!(target, CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss) {
                        let reason = if matches!(target, CaptureTarget::Content | CaptureTarget::ContentNav)
                            && self.content_pair.cancel_keeps_view(contact_id)
                        {
                            TouchCancelReason::KeepView
                        } else {
                            TouchCancelReason::Rollback
                        };
                        self.deliver_touch_with_reason(target, contact_id, PointerPhase::Cancel, pos, scale, None, None, time, PalmTouch::NONE, reason, &mut content);
                    }
                }
                self.content_pair.clear();
                self.content_touch_candidate = None;
                if !content.is_empty() {
                    emit(RouterAction::ContentTouch(content));
                }
            }
            RouterInput::Pinch {
                phase,
                origin_logical,
                delta_logical,
                scale_factor,
                gesture_scale,
                rotation_radians,
                time_ns,
                explicit_end,
            } => {
                let terminal = matches!(phase, GesturePhase::End | GesturePhase::Cancel);
                if phase == GesturePhase::Begin {
                    if self.hits_ready(None) { self.stop_canvas_scroll(&mut emit); }
                    self.flush_touch(&mut emit);
                    let origin = origin_logical.unwrap_or(self.pointer_logical);
                    self.end_active_pinch(time_ns, &mut emit);
                    self.pinch_explicit_end = explicit_end;
                    self.pinch_ignored = !self.touch_contacts.is_empty()
                        || self.pointer_captured_by_ui()
                        || self.has_consuming_popup()
                        || self.pen_captures.values().any(|c| c.target != CaptureTarget::Content && !c.target.is_ignored())
                        || !self.hits_ready(None)
                        || self.hits_ui(origin, ctk_scene::HitPointerKind::Mouse);
                }
                if self.pinch_ignored {
                    self.pinch_ignored = !terminal;
                    return;
                }
                if phase != GesturePhase::Begin && self.pinch_scale.is_none() {
                    return;
                }
                self.flush_touch(&mut emit);
                let orig = match phase {
                    GesturePhase::End | GesturePhase::Cancel => origin_logical.unwrap_or([0.0, 0.0]),
                    GesturePhase::Begin | GesturePhase::Update => origin_logical.unwrap_or(self.pointer_logical),
                };
                let scale = gesture_scale.unwrap_or(match phase {
                    GesturePhase::Begin => 1.0,
                    GesturePhase::Update | GesturePhase::End | GesturePhase::Cancel => self.pinch_scale.unwrap_or(1.0),
                });
                if !scale.is_finite() || scale <= 0.0 || !rotation_radians.is_finite() || !orig.into_iter().chain(delta_logical).all(f32::is_finite) {
                    if terminal { self.end_active_pinch(time_ns, &mut emit); } else {
                        self.pinch_explicit_end = false;
                        if phase == GesturePhase::Begin { self.pinch_ignored = true; }
                    }
                    return;
                }
                let explicit_end = if terminal { std::mem::take(&mut self.pinch_explicit_end) } else { self.pinch_explicit_end };
                self.pinch_scale = (!terminal).then_some(scale);
                let output_scale = OutputScale::new(scale_factor);
                emit(RouterAction::ContentPinch {
                    phase,
                    origin_physical: Point::<WindowLogical>::from_array(orig)
                        .to_physical(output_scale)
                        .to_array(),
                    delta_physical: Point::<WindowLogical>::from_array(delta_logical)
                        .to_physical(output_scale)
                        .to_array(),
                    scale,
                    rotation: rotation_radians,
                    time_ns,
                    explicit_end,
                });
            }
            RouterInput::TrackpadTouch { slot, phase, position_logical, scale, time_ns } => {
                let position_physical = position_logical.map(|n| n * scale);
                match phase {
                    PointerPhase::Down => {
                        self.stop_canvas_scroll(&mut emit);
                        if self.trackpad_touches.is_empty() {
                            self.flush_touch(&mut emit);
                            self.trackpad_ignored = !self.touch_contacts.is_empty()
                                || !self.hits_ready(None)
                                || self.hits_ui(self.pointer_logical, ctk_scene::HitPointerKind::Mouse);
                        }
                        self.trackpad_touches.insert(slot, (self.next_touch_id, position_physical));
                        self.next_touch_id += 1;
                    }
                    _ => match self.trackpad_touches.get_mut(&slot) {
                        Some((_, last)) => *last = position_physical,
                        None => return,
                    },
                }
                let (id, _) = self.trackpad_touches[&slot];
                if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
                    self.trackpad_touches.remove(&slot);
                }
                if !self.trackpad_ignored {
                    emit(RouterAction::ContentTrackpadTouch { id, phase, position_physical, time_ns });
                }
            }
            RouterInput::Key { key, time_ns } => {
                if matches!(key, ctk::KeyEvent::Press { .. }) { self.stop_canvas_scroll(&mut emit); }
                if matches!(key, ctk::KeyEvent::Press { .. } | ctk::KeyEvent::End(ctk::KeyEnd::Released(_))) {
                    self.flush_touch(&mut emit);
                }
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::Key {
                    key,
                    input_ns: time_ns,
                });
            }
            RouterInput::Back { time_ns } => {
                self.flush_touch(&mut emit);
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::Back { input_ns: time_ns });
            }
            RouterInput::BackGesture { phase, time_ns } => {
                self.flush_touch(&mut emit);
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::BackGesture { phase, input_ns: time_ns });
            }
            RouterInput::Ime { ime, time_ns } => {
                self.flush_touch(&mut emit);
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::Ime {
                    ime,
                    input_ns: time_ns,
                });
            }
            RouterInput::Lifecycle { state, scale, time } => {
                if state != Lifecycle::Active && state != self.shared.shell.lifecycle() {
                    self.stop_canvas_scroll(&mut emit);
                    self.end_contacts(scale, time, &mut emit);
                    emit(RouterAction::ContentBlur);
                }
                PlatformEvent::Lifecycle(state).publish(&self.shared, &self.comp_tx, &self.ui_tx);
            }
            RouterInput::WindowFocus { focused, scale, time } => {
                if !focused {
                    self.suspend_contacts(TouchCancelReason::Rollback, scale, time, &mut emit);
                }
                self.ui_tx.send(ShellUiMsg::WindowFocus(focused));
            }
            RouterInput::Drop(input) => {
                if input.phase != DropPhase::Leave {
                    self.flush_touch(&mut emit);
                }
                let presentation = (input.phase != DropPhase::Leave)
                    .then(|| self.shared.ui.pin_presented_scene_at(input.position_logical)).flatten();
                self.ui_tx.send(ShellUiMsg::Drop { input, presentation });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn route_contact(
        &mut self,
        input: ContactInput,
        pinned: Option<&Arc<PresentedHitSnapshot>>,
        emit: &mut impl FnMut(RouterAction),
    ) {
        let ContactInput { batch, scale, modifiers, press_grant } = input;
        if batch.validate().is_err() {
            return;
        }
        let device_id = batch.device().id;
        let tool_id = batch.contact();
        let source = ctk::PenHandoffSource { device_id, contact: tool_id, tool_kind: batch.tool() as u8 };
        let scale = scale.max(f32::EPSILON);
        let logical = |sample: &ValidatedSample| [sample.position[0] / scale, sample.position[1] / scale];
        let (first, last) = (*batch.first(), *batch.last());
        let hover = first.phase == PenPhase::Hover && last.phase == PenPhase::Hover;
        let resumed_leave = if batch.kind() == BatchKind::Real {
            if let Some((pending_tool, due_ns)) = self.pending_pen_button_leave {
                if pending_tool == tool_id && first.time_ns < due_ns {
                    self.pending_pen_button_leave = None;
                    true
                } else {
                    self.cancel_pen_side_button([0.0, 0.0], first.time_ns.min(due_ns));
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        let mut was_ignored = !hover && first.phase != PenPhase::Down && self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored());
        let (route, dismiss_surfaces) = match batch.kind() {
            BatchKind::Real => {
                if first.phase == PenPhase::Down && self.hits_ready(pinned) { self.stop_canvas_scroll(&mut *emit); }
                self.flush_touch(&mut *emit);
                let mut route = PenRoute::Content;
                let mut dismiss: Arc<[ctk_scene::SurfaceId]> = Arc::default();
                if first.phase == PenPhase::Down {
                    let (r, d) = self.route_pen_down(source, logical(&first), first.tilt, scale, modifiers, press_grant, pinned, first.time_ns, &mut *emit);
                    route = r;
                    dismiss = d;
                    was_ignored = self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored());
                }
                if first.phase != PenPhase::Down || (batch.samples().len() > 1 && last.phase != PenPhase::Down) {
                    let next = self.route_pen(source, last.phase, logical(&last), last.tilt, scale, modifiers, (first.time_ns, last.time_ns), &mut *emit);
                    route = match (route, next) {
                        (PenRoute::Content, PenRoute::Content) => PenRoute::Content,
                        (PenRoute::Consumed, _) | (_, PenRoute::Consumed) => PenRoute::Consumed,
                        _ => PenRoute::Ui,
                    };
                }
                let to_content = route == PenRoute::Content;
                for sample in batch.samples() {
                    if let Some(estimate) = sample.estimate {
                        self.pen_estimate_routes.record(device_id, tool_id, estimate.token, to_content);
                    }
                }
                (route, dismiss)
            }
            BatchKind::Predicted => {
                if self.pen_captures.get(&tool_id).is_none_or(|c| c.target == CaptureTarget::Content) {
                    self.flush_touch(&mut *emit);
                    (PenRoute::Content, Arc::default())
                } else {
                    (PenRoute::Consumed, Arc::default())
                }
            }
            BatchKind::Correction => {
                if self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored()) {
                    return;
                }
                let mut saw_content = false;
                let mut saw_non_content = false;
                for sample in batch.samples() {
                    if let Some(estimate) = sample.estimate {
                        match self.pen_estimate_routes.get(device_id, tool_id, estimate.token) {
                            Some(true) => saw_content = true,
                            Some(false) => saw_non_content = true,
                            None => {}
                        }
                    }
                }
                let to_content = if saw_non_content {
                    false
                } else if saw_content {
                    true
                } else {
                    self.pen_captures.get(&tool_id).is_none_or(|c| c.target == CaptureTarget::Content)
                };
                if to_content {
                    self.flush_touch(&mut *emit);
                    (PenRoute::Content, Arc::default())
                } else {
                    (PenRoute::Consumed, Arc::default())
                }
            }
        };
        if batch.kind() == BatchKind::Real && (hover || route != PenRoute::Content || resumed_leave) {
            let ignored = was_ignored
                || (!hover && self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored()));
            if ignored {
                if resumed_leave {
                    self.cancel_pen_side_button(logical(&last), last.time_ns);
                }
            } else if hover || route != PenRoute::Content {
                if last.phase == PenPhase::Cancel {
                    self.cancel_pen_side_button(logical(&last), last.time_ns);
                } else if batch.button() != self.pen_side_button {
                    self.pen_side_button = batch.button();
                    self.ui_tx.send(ShellUiMsg::PenButton {
                        button: batch.button(),
                        position_logical: logical(&last),
                        canceled: false,
                        input_ns: last.time_ns,
                    });
                }
            } else if last.phase == PenPhase::Cancel {
                self.cancel_pen_side_button(logical(&last), last.time_ns);
            }
        }
        if route != PenRoute::Content {
            if route == PenRoute::Ui && batch.kind() == BatchKind::Real && self.shared.ui.presented_hits.load().regions.pen_surface_at(logical(&last)) {
                emit(RouterAction::PenSurfaceContact { batch });
            }
            return;
        }
        let ends_hover = last.phase == PenPhase::Up && self.content_hover.is_none();
        emit(RouterAction::ContentContact { batch, route: ContactRoute::Direct, dismiss_surfaces });
        if ends_hover {
            emit(RouterAction::ContentPointerHover(None));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn route_pen_down(
        &mut self, source: ctk::PenHandoffSource, position_logical: [f32; 2], tilt: [f32; 2], scale: f32, modifiers: KeyModifiers,
        press_grant: Option<PressGrant>, pinned: Option<&Arc<PresentedHitSnapshot>>, input_ns: u64, mut emit: impl FnMut(RouterAction),
    ) -> (PenRoute, Arc<[ctk_scene::SurfaceId]>) {
        let tool_id = source.contact;
        self.sync_palm();
        if let Some(old_pos) = self.pen_captures.get(&tool_id).map(|c| c.pos) {
            if self.route_pen(source, PenPhase::Cancel, position_logical, tilt, scale, modifiers, (input_ns, input_ns), &mut emit) == PenRoute::Content {
                emit(RouterAction::ContentEndHeldPens);
            } else {
                self.cancel_pen_side_button(old_pos, input_ns);
            }
        }
        if !self.hits_ready(pinned) {
            self.arbiter.clear_pen_handoff();
            self.pen_captures.insert(tool_id, ContactCapture::new(position_logical, CaptureTarget::Suppressed));
            return (PenRoute::Consumed, Arc::default());
        }
        let other_adjustment = (matches!(self.pointer_capture, Some((CaptureTarget::Ui, _))) && self.pointer_adjustment)
            || self.pen_captures.iter().any(|(&id, c)| id != tool_id && c.target == CaptureTarget::Ui && c.adjustment);
        let route = self.classify_press(pinned, PressQuery { pos: position_logical, kind: ctk_scene::HitPointerKind::Pen, allow_dismiss: true, primary: true, controls_ignored: false, other_adjustment, pen_tilt: Some(tilt) });
        let content_landing = matches!(&route, PressRoute::Content { canvas_plan, .. } if !canvas_plan.as_ref().is_some_and(|p| p.pen.blocks_canvas));
        let ui_adjustment = matches!(route, PressRoute::Ui { adjustment: true, .. });
        let geometry = self.shared.shell.layout.load().palm_geometry();
        let active = self.active_touch_positions();
        let spared: Vec<u64> = if content_landing || ui_adjustment {
            let drained = self.shared.ui.drained_touches();
            self.touch_contacts.values()
                .filter(|(id, c)| Self::is_live_touch_adjustment(*id, c, &drained))
                .map(|&(id, _)| id)
                .collect()
        } else {
            Vec::new()
        };
        let actions = self.arbiter.on_pen_down_with(
            tool_id, position_logical, Some(tilt), geometry, &active,
            |id| spared.contains(&id),
            |id| self.content_pair.keeps_view(id),
        );
        let has_survivor = actions.iter().any(|&(id, act)| act == ctk::PenTouchAction::Continue && spared.contains(&id));
        self.cancel_palm_touches(&actions, scale, InputTimestamp::same(input_ns), &mut emit);
        self.content_touch_candidate = None;
        self.shared.shell.remember_hover(None);
        self.second_tap.note_press(PointerSource::Pen { tool_id }, position_logical, input_ns, &route, &self.shared.shell.layout.load());
        let (content_deferred, pass_through_dismiss) = match route {
            PressRoute::Ignored => return (PenRoute::Consumed, Arc::default()),
            PressRoute::Menu { generation, rows_id, row, .. } => {
                self.withdraw_content_hover(&mut emit);
                self.pen_captures.insert(tool_id, ContactCapture::new(position_logical, CaptureTarget::Menu { generation, rows_id, row }));
                self.send_menu_contact(generation, rows_id, row, PointerSource::Pen { tool_id }, PointerPhase::Down, position_logical, input_ns, PalmTouch::NONE);
                return (PenRoute::Consumed, Arc::default());
            }
            PressRoute::Dismiss { popups_down, popups_up, .. } => {
                self.apply_surface_dismissal(popups_down, input_ns);
                self.withdraw_content_hover(&mut emit);
                self.pen_captures.insert(tool_id, ContactCapture::with_deferred(position_logical, CaptureTarget::PopupDismissal, PendingDismissal::default().with_popups(popups_up)));
                return (PenRoute::Consumed, Arc::default());
            }
            PressRoute::Ui { presentation, popup_down, popup_up, popup_state, adjustment, .. } => {
                let paired = adjustment && has_survivor;
                if adjustment && (other_adjustment || has_survivor) { self.clear_adjustment_popup_dismissals(); }
                let (popup_down, popup_up, popup_state) = if paired {
                    (Arc::default(), Arc::default(), popup_state.without_dismissals())
                } else {
                    (popup_down, popup_up, popup_state)
                };
                self.apply_surface_dismissal(popup_down, input_ns);
                self.withdraw_content_hover(&mut emit);
                self.pen_over_chrome = true;
                self.remember_hover(position_logical, PointerSource::Pen { tool_id }, modifiers);
                let slop = presentation.regions.touch_slop();
                self.pen_captures.insert(tool_id, ContactCapture::with_deferred(position_logical, CaptureTarget::Ui, PendingDismissal::default().with_popups(popup_up)).with_adjustment(adjustment, slop, None));
                let palm = if paired { PalmTouch::PAIRED_CONTROL } else { PalmTouch::NONE };
                self.deliver_ui_pointer_with(PointerPhase::Down, PointerSource::Pen { tool_id }, position_logical, modifiers, press_grant, Some(presentation), popup_state, input_ns, false, palm);
                return (PenRoute::Ui, Arc::default());
            }
            PressRoute::Content { presentation, canvas_plan: Some(plan), .. } => {
                let deferred = PendingDismissal::default().with_popups(Arc::clone(&plan.pen.popup_up));
                if plan.pen.blocks_canvas {
                    self.apply_surface_dismissal(ctk_scene::merge_surface_ids(&plan.pen.popup_down, &plan.pen.surface_down), input_ns);
                    self.withdraw_content_hover(&mut emit);
                    self.pen_captures.insert(tool_id, ContactCapture::with_deferred(position_logical, CaptureTarget::PopupDismissal, deferred.with_surfaces(plan.pen.surface_up)));
                    return (PenRoute::Consumed, Arc::default());
                }
                if has_survivor {
                    self.clear_adjustment_popup_dismissals();
                    (PendingDismissal::default(), Arc::default())
                } else {
                    self.apply_surface_dismissal(Arc::clone(&plan.pen.popup_down), input_ns);
                    let pass_down = self.resolve_pass_through_down(&presentation, plan.pen.surface_down);
                    (deferred.with_surfaces(plan.pen.surface_up), pass_down)
                }
            }
            PressRoute::Content { canvas_plan: None, .. } => {
                if has_survivor { self.clear_adjustment_popup_dismissals(); }
                (PendingDismissal::default(), Arc::default())
            }
        };
        self.pen_captures.insert(tool_id, ContactCapture::with_deferred(position_logical, CaptureTarget::Content, content_deferred));
        self.content_hover = None;
        if self.pen_over_chrome {
            self.pen_over_chrome = false;
            self.ui_tx.send(ShellUiMsg::PointerHover { position_logical: None, source: Some(PointerSource::Pen { tool_id }), modifiers, input_ns });
        }
        (PenRoute::Content, pass_through_dismiss)
    }

    #[allow(clippy::too_many_arguments)]
    fn route_pen(
        &mut self,
        source: ctk::PenHandoffSource,
        phase: PenPhase,
        position_logical: [f32; 2],
        tilt: [f32; 2],
        scale: f32,
        modifiers: KeyModifiers,
        (first_ns, input_ns): (u64, u64),
        mut emit: impl FnMut(RouterAction),
    ) -> PenRoute {
        let tool_id = source.contact;
        self.sync_palm();
        match phase {
            PenPhase::Move => {
                if self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored()) {
                    self.arbiter.clear_pen_handoff();
                    return PenRoute::Consumed;
                }
                let _ = self.arbiter.on_pen_event(tool_id, PointerPhase::Move, Some(position_logical), Some(tilt), None);
                let Some(capture) = self.pen_captures.get_mut(&tool_id) else {
                    return PenRoute::Content;
                };
                capture.pos = position_logical;
                let target = capture.target;
                match target {
                    CaptureTarget::Content => PenRoute::Content,
                    CaptureTarget::Ui => {
                        self.remember_hover(position_logical, PointerSource::Pen { tool_id }, modifiers);
                        self.deliver_ui_pointer(
                            PointerPhase::Move,
                            PointerSource::Pen { tool_id },
                            position_logical,
                            modifiers,
                            None,
                            None,
                            input_ns,
                        );
                        PenRoute::Ui
                    }
                    CaptureTarget::Menu { generation, rows_id, row } => {
                        self.send_menu_contact(
                            generation,
                            rows_id,
                            row,
                            PointerSource::Pen { tool_id },
                            PointerPhase::Move,
                            position_logical,
                            input_ns,
                            PalmTouch::NONE,
                        );
                        PenRoute::Consumed
                    }
                    CaptureTarget::ExclusiveUi | CaptureTarget::ContentNav | CaptureTarget::EdgeBack | CaptureTarget::PendingEdge | CaptureTarget::PendingDismiss | CaptureTarget::PopupDismissal | CaptureTarget::Suppressed | CaptureTarget::Swallowed => PenRoute::Consumed,
                }
            }
            PenPhase::Up | PenPhase::Cancel => {
                if self.pen_captures.get(&tool_id).is_some_and(|c| c.target.is_ignored()) {
                    self.pen_captures.remove(&tool_id);
                    let _ = self.arbiter.on_pen_event(tool_id, PointerPhase::Cancel, None, None, None);
                    return PenRoute::Consumed;
                }
                let capture = self.pen_captures.remove(&tool_id);
                let pos = if phase == PenPhase::Cancel {
                    capture.as_ref().map_or(position_logical, |c| c.pos)
                } else {
                    position_logical
                };
                let _ = self.arbiter.on_pen_event(
                    tool_id,
                    if phase == PenPhase::Up { PointerPhase::Up } else { PointerPhase::Cancel },
                    Some(pos),
                    Some(tilt),
                    (phase == PenPhase::Up).then_some((source, input_ns)),
                );
                if phase == PenPhase::Up {
                    self.remember_hover(pos, PointerSource::Pen { tool_id }, modifiers);
                } else {
                    self.shared.shell.clear_hover_source(PointerSource::Pen { tool_id });
                }
                let target = capture.map(|c| {
                    if phase == PenPhase::Up {
                        self.commit_pending_dismissal(c.deferred, input_ns);
                    }
                    c.target
                });
                let Some(target) = target.filter(|t| *t != CaptureTarget::Content) else {
                    let over_chrome = self.hits_ui(pos, ctk_scene::HitPointerKind::Pen);
                    self.content_hover = (phase == PenPhase::Up && !over_chrome)
                        .then_some(PointerSource::Pen { tool_id });
                    if phase == PenPhase::Up && over_chrome {
                        self.pen_over_chrome = true;
                        self.ui_tx.send(ShellUiMsg::PointerHover {
                            position_logical: Some(pos), source: Some(PointerSource::Pen { tool_id }), modifiers, input_ns,
                        });
                    }
                    return PenRoute::Content;
                };
                match target {
                    CaptureTarget::Ui => {
                        let contact_phase = if phase == PenPhase::Cancel {
                            self.pen_over_chrome = false;
                            PointerPhase::Cancel
                        } else {
                            PointerPhase::Up
                        };
                        self.deliver_ui_pointer(
                            contact_phase,
                            PointerSource::Pen { tool_id },
                            pos,
                            modifiers,
                            None,
                            None,
                            input_ns,
                        );
                        PenRoute::Ui
                    }
                    CaptureTarget::Menu { generation, rows_id, row } => {
                        let contact_phase = if phase == PenPhase::Cancel { PointerPhase::Cancel } else { PointerPhase::Up };
                        self.send_menu_contact(
                            generation,
                            rows_id,
                            row,
                            PointerSource::Pen { tool_id },
                            contact_phase,
                            pos,
                            input_ns,
                            PalmTouch::NONE,
                        );
                        PenRoute::Consumed
                    }
                    _ => PenRoute::Consumed,
                }
            }
            PenPhase::Down => unreachable!(),
            PenPhase::Hover => {
                if let Some(ContactCapture { target, .. }) = self.pen_captures.get(&tool_id) {
                    if target.is_ignored() || *target == CaptureTarget::Content {
                        self.pen_captures.remove(&tool_id);
                    } else {
                        self.arbiter.clear_pen_handoff();
                        self.withdraw_content_hover(&mut emit);
                        return PenRoute::Consumed;
                    }
                }
                if !self.hits_ready(None) {
                    self.arbiter.clear_pen_handoff();
                    self.withdraw_content_hover(&mut emit);
                    return PenRoute::Consumed;
                }
                let geometry = self.shared.shell.layout.load().palm_geometry();
                let mut active = self.active_touch_positions();
                active.retain(|&(id, _)| !self.content_pair.is_moving_pair_driver(id));
                let actions = self.arbiter.observe_pen_hover(Some((source, first_ns)), position_logical, Some(tilt), geometry, &active);
                self.cancel_palm_touches(&actions, scale, InputTimestamp::same(input_ns), &mut emit);
                if let Some((menu, curve)) = self.active_menu() && menu.contains(position_logical, curve) {
                    self.shared.shell.clear_hover_source(PointerSource::Pen { tool_id });
                    if self.pen_over_chrome {
                        self.pen_over_chrome = false;
                        self.ui_tx.send(ShellUiMsg::PointerHover {
                            position_logical: None,
                            source: Some(PointerSource::Pen { tool_id }),
                            modifiers,
                            input_ns,
                        });
                    }
                    self.ui_tx.send(ShellUiMsg::MenuPointerMotion {
                        generation: menu.generation,
                        position_logical,
                    });
                    self.withdraw_content_hover(&mut emit);
                    return PenRoute::Consumed;
                }
                self.remember_hover(position_logical, PointerSource::Pen { tool_id }, modifiers);
                if self.hits_ui(position_logical, ctk_scene::HitPointerKind::Pen) {
                    self.pen_over_chrome = true;
                    self.ui_tx.send(ShellUiMsg::PointerHover {
                        position_logical: Some(position_logical),
                        source: Some(PointerSource::Pen { tool_id }),
                        modifiers,
                        input_ns,
                    });
                    self.withdraw_content_hover(&mut emit);
                    return PenRoute::Ui;
                }
                if self.pen_over_chrome {
                    self.pen_over_chrome = false;
                    self.ui_tx.send(ShellUiMsg::PointerHover {
                        position_logical: Some(position_logical),
                        source: Some(PointerSource::Pen { tool_id }),
                        modifiers,
                        input_ns,
                    });
                }
                self.content_hover = Some(PointerSource::Pen { tool_id });
                PenRoute::Content
            }
        }
    }

    fn pen_leave(&mut self, tool_id: u64, input_ns: u64, hold_button: bool, mut emit: impl FnMut(RouterAction)) {
        self.arbiter.end_pen_hover();
        let _ = self.arbiter.on_pen_event(tool_id, PointerPhase::Leave, None, None, None);
        self.shared.shell.clear_hover_source(PointerSource::Pen { tool_id });
        let was_over_chrome = std::mem::take(&mut self.pen_over_chrome);
        if hold_button
            && self.pen_side_button != content_input::PressButton::Primary
            && self.pending_pen_button_leave.is_none_or(|(id, _)| id == tool_id)
        {
            self.pending_pen_button_leave = Some((tool_id, input_ns.saturating_add(PEN_LEAVE_BUTTON_GRACE_NS)));
        } else {
            self.cancel_pen_side_button([0.0, 0.0], input_ns);
        }
        if let Some(ContactCapture { pos: last_pos, target: CaptureTarget::Ui, .. }) = self.pen_captures.remove(&tool_id) {
            self.deliver_ui_pointer(
                PointerPhase::Cancel,
                PointerSource::Pen { tool_id },
                last_pos,
                KeyModifiers::default(),
                None,
                None,
                input_ns,
            );
        } else if was_over_chrome {
            self.ui_tx.send(ShellUiMsg::PointerHover {
                position_logical: None,
                source: Some(PointerSource::Pen { tool_id }),
                modifiers: KeyModifiers::default(),
                input_ns,
            });
        }
        self.leave_content_source(PointerSource::Pen { tool_id }, &mut emit);
    }

}

pub fn dispatch_content_action(
    sink: Option<&Arc<dyn ContentEventSink>>,
    action: RouterAction,
) {
    let event = match action {
        RouterAction::ContentPointer {
            id,
            phase,
            button,
            position_physical,
            time,
            dismiss_surfaces,
        } => RoutedContentEvent::Pointer {
            id,
            phase,
            button,
            position_physical,
            time,
            dismiss_surfaces,
        },
        RouterAction::ContentPointerHover(hover) => RoutedContentEvent::PointerHover(hover),
        RouterAction::ContentContact { batch, route, dismiss_surfaces } => RoutedContentEvent::Contact { batch, route, dismiss_surfaces },
        RouterAction::PenSurfaceContact { batch } => RoutedContentEvent::PenSurfaceContact { batch },
        RouterAction::ContentBlur => RoutedContentEvent::Blur,
        RouterAction::ContentEndHeldPens => RoutedContentEvent::EndHeldPens,
        RouterAction::ContentTouch(contacts) => RoutedContentEvent::Touch(contacts),
        RouterAction::ContentPinch {
            phase,
            origin_physical,
            delta_physical,
            scale,
            rotation,
            time_ns,
            explicit_end,
        } => RoutedContentEvent::Pinch {
            phase,
            origin_physical,
            delta_physical,
            scale,
            rotation,
            time_ns,
            explicit_end,
        },
        RouterAction::ContentTrackpadTouch { id, phase, position_physical, time_ns } =>
            RoutedContentEvent::TrackpadTouch { id, phase, position_physical, time_ns },
        RouterAction::ContentScroll(scroll) => RoutedContentEvent::Scroll(scroll),
        RouterAction::ContentStopScroll => RoutedContentEvent::StopScroll,
    };
    if let Some(sink) = sink {
        sink.on_content_event(event);
    }
}

#[cfg(test)]
#[path = "../tests/support/count_allocations.rs"]
mod allocations;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::LoopWaker;
    use ctk::{DirectScrollTarget, KeyModifiers, ScrollAreaKey};
    use ctk_scene::{HitRegionBuilder, Radii, Rect, ShapeKind, TransformId};
    use std::sync::mpsc;

    fn test_surface(
        id: u64,
        preset: ctk_scene::SurfacePreset,
    ) -> Arc<[ctk_scene::SurfaceEntry]> {
        Arc::from([ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::session(id), preset)])
    }

    fn test_menu_surface(
        generation: u64,
        parent: Option<ctk_scene::SurfaceId>,
    ) -> ctk_scene::SurfaceEntry {
        let mut entry = ctk_scene::SurfaceEntry::new(
            ctk_scene::SurfaceId::menu(generation),
            ctk_scene::SurfacePreset::POPUP_MENU,
        );
        if let Some(parent) = parent {
            entry = entry.with_parent(parent);
        }
        entry
    }

    struct NoopWaker;
    impl LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _deadline_ns: Option<u64>) {}
    }

    fn content(actions: &[RouterAction]) -> Vec<ContentTouch> {
        actions.iter().flat_map(|action| match action {
            RouterAction::ContentTouch(touches) => touches.clone(),
            _ => Vec::new(),
        }).collect()
    }

    fn pointer_enter(position_logical: [f32; 2]) -> RouterInput {
        RouterInput::PointerEnter { position_logical, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(0) }
    }

    struct RouterFixture {
        shared: Arc<RuntimeCore>,
        router: InputRouter,
        comp_rx: mpsc::Receiver<CompMsg>,
        ui_rx: mpsc::Receiver<ShellUiMsg>,
        normalizers: HashMap<u64, ContactNormalizer>,
    }

    impl RouterFixture {
        fn new() -> Self {
            let shared = Arc::new(RuntimeCore::default());
            let mut hit_builder = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            hit_builder.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
            shared.ui.set_hit_regions(hit_builder.build());
            let (comp_tx, comp_rx) = mpsc::channel();
            let (ui_tx, ui_rx) = mpsc::channel();
            let comp_sender = CompSender::new(comp_tx, Arc::new(NoopWaker));
            let router =
                InputRouter::new(shared.clone(), comp_sender, ShellUiSender::from_channel(ui_tx));
            Self {
                shared,
                router,
                comp_rx,
                ui_rx,
                normalizers: HashMap::new(),
            }
        }

        fn publish_menu(&self, generation: u64, rect: Rect, rows_id: u64) {
            let mut regions = self.shared.ui.presented_hits().regions.as_ref().clone();
            let mut surfaces: Vec<_> = regions
                .surfaces()
                .iter()
                .copied()
                .filter(|e| e.id.owner != ctk_scene::SurfaceOwner::Menu)
                .collect();
            surfaces.push(test_menu_surface(generation, None));
            regions = regions.with_surfaces(Arc::from(surfaces), 8.0);
            regions.4 = Some(ctk_scene::PresentedMenu {
                generation,
                panes: Arc::from([ctk_scene::PresentedMenuPane {
                    id: 1,
                    rows_id,
                    outline: ctk_scene::PopupOutline::rectangular(rect),
                    rows: Arc::from([]),
                }]),
            });
            self.shared.ui.set_hit_regions(regions);
        }

        fn clear_menu(&self) {
            let mut regions = self.shared.ui.presented_hits().regions.as_ref().clone();
            let surfaces: Vec<_> = regions
                .surfaces()
                .iter()
                .copied()
                .filter(|e| e.id.owner != ctk_scene::SurfaceOwner::Menu)
                .collect();
            regions = regions.with_surfaces(Arc::from(surfaces), 8.0);
            regions.4 = None;
            self.shared.ui.set_hit_regions(regions);
        }

        fn send(&mut self, input: RouterInput) -> Vec<RouterAction> {
            let mut actions = Vec::new();
            self.router.handle(input, |a| actions.push(a));
            actions
        }

        fn pen(
            &mut self,
            tool: u64,
            phase: PenPhase,
            pos: [f32; 2],
            ns: u64,
        ) -> (bool, Vec<RouterAction>) {
            self.pen_with(tool, phase, pos, KeyModifiers::default(), None, ns)
        }

        fn pen_with(
            &mut self,
            tool: u64,
            phase: PenPhase,
            pos: [f32; 2],
            modifiers: KeyModifiers,
            press_grant: Option<PressGrant>,
            ns: u64,
        ) -> (bool, Vec<RouterAction>) {
            let normalizer = self.normalizers.entry(tool).or_default();
            let Some(batch) = try_test_batch_with(normalizer, tool, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(phase, pos, ns)]) else {
                return (false, Vec::new());
            };
            let actions = self.send(RouterInput::Contact(ContactInput { batch, scale: 1., modifiers, press_grant }));
            let to_content = actions.iter().any(|action| matches!(action, RouterAction::ContentContact { .. }));
            let mut routed = Vec::new();
            let mut after_content = false;
            for action in actions {
                let skip = matches!(action, RouterAction::ContentContact { .. })
                    || (after_content && matches!(action, RouterAction::ContentPointerHover(None)));
                after_content = matches!(action, RouterAction::ContentContact { .. });
                if !skip {
                    routed.push(action);
                }
            }
            (to_content, routed)
        }
    }

    fn test_sample(phase: PenPhase, position: [f32; 2], time_ns: u64) -> Sample {
        Sample { position, pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None }
    }

    fn try_test_batch_with(
        normalizer: &mut ContactNormalizer,
        tool: u64,
        button: content_input::PressButton,
        kind: BatchKind,
        samples: &[Sample],
    ) -> Option<ContentBatch> {
        let device = Arc::new(InputDevice {
            id: tool,
            class: content_input::DeviceClass::Pen,
            identity: Default::default(),
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::default(),
            buttons: 1,
            tilt_frame: InputDevice::UPRIGHT_TILT,
        });
        let meta = BatchMeta::new(device, tool, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, samples[0].time_ns)
            .with_button(button);
        let mut batches = match kind {
            BatchKind::Real => normalizer.normalize_real(meta, samples),
            BatchKind::Predicted => normalizer.normalize_predicted(meta, samples),
            BatchKind::Correction => normalizer.normalize_correction(meta, samples),
        };
        batches.pop()
    }

    fn test_batch_with(
        normalizer: &mut ContactNormalizer,
        tool: u64,
        button: content_input::PressButton,
        kind: BatchKind,
        samples: &[Sample],
    ) -> ContentBatch {
        try_test_batch_with(normalizer, tool, button, kind, samples).expect("normalized test batch")
    }

    fn test_grant(serial: u32) -> PressGrant {
        PressGrant::from_native_boundary(ctk::PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial))
    }

    #[test]
    fn a_touch_frame_orders_each_finger_sample_by_time_and_reaches_the_canvas_together() {
        use PointerPhase::{Down, Move};
        let mut f = RouterFixture::new();
        let sample = |slot, phase, x, ms: u64| TouchInput { slot, phase, position_logical: Some([x, 300.]),
            press_grant: None, time: InputTimestamp::same(ms * 1_000_000) };
        assert!(RouterInput::touch_frame(1., Vec::new()).is_none());
        assert_eq!(f.send(RouterInput::touch_frame(1., vec![sample(0, Down, 400., 1), sample(1, Down, 600., 1)]).unwrap()).len(), 1);
        let moved = f.send(RouterInput::touch_frame(1., vec![sample(0, Move, 395., 2), sample(0, Move, 390., 6),
            sample(1, Move, 605., 4), sample(1, Move, 610., 8)]).unwrap());
        let [RouterAction::ContentTouch(touches)] = moved.as_slice() else { panic!("expected one canvas batch: {moved:?}") };
        assert_eq!(touches.iter().map(|touch| (touch.position_physical[0], touch.time.event_ns / 1_000_000)).collect::<Vec<_>>(),
            [(395., 2), (605., 4), (390., 6), (610., 8)]);
    }

    #[test]
    fn unlocated_touch_cannot_claim_or_move_and_terminals_use_the_captured_point() {
        use PointerPhase::{Cancel, Down, Move, Up};
        for terminal in [Up, Cancel] {
            let mut f = RouterFixture::new();
            let touch = |phase, position_logical| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 4, phase, position_logical, press_grant: None, time: InputTimestamp::same(10) }] };
            for pos in [None, Some([f32::NAN, 40.])] {
                assert!(f.send(touch(Down, pos)).is_empty());
                assert!(f.ui_rx.try_recv().is_err());
            }
            let down = f.send(touch(Down, Some([400., 200.])));
            let [ContentTouch { id, .. }] = content(&down)[..] else { panic!("expected canvas contact") };
            let moved = [510., 180.];
            assert!(matches!(content(&f.send(touch(Move, Some(moved)))).as_slice(),
                [ContentTouch { position_physical, .. }] if *position_physical == moved));
            assert!(f.send(touch(Down, None)).is_empty());
            assert!(f.send(touch(Move, Some([moved[0], f32::INFINITY]))).is_empty());
            assert!(f.send(touch(Move, None)).is_empty());
            assert!(matches!(content(&f.send(touch(terminal, None))).as_slice(),
                [ContentTouch { id: ended, phase, position_physical, .. }]
                    if *ended == id && *phase == terminal && *position_physical == moved));
            assert!(f.send(touch(terminal, None)).is_empty());
        }
    }

    #[test]
    fn delayed_delivery_preserves_two_finger_chord_time_on_ui_and_content() {
        use PointerPhase::{Down, Up};
        for (x, ui) in [(50.0, true), (500.0, false)] {
            let mut f = RouterFixture::new();
            let mut timestamps = Vec::new();
            for (slot, phase, device_ms, receipt_ms) in [(0, Down, 1000, 1000), (1, Down, 1010, 1010),
                (0, Up, 1075, 1075), (1, Up, 1090, 1540)] {
                let actions = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot, phase, press_grant: None, position_logical: (phase == Down).then_some([x + 20.0 * slot as f32, 100.0]), time: InputTimestamp::new(device_ms * 1_000_000, receipt_ms * 1_000_000) }] });
                let timestamp = if ui {
                    assert!(actions.is_empty());
                    let ShellUiMsg::Pointer { source: PointerSource::Touch { .. }, phase: received, input_ns, .. } = f.ui_rx.try_recv().unwrap()
                        else { panic!("expected UI touch") };
                    assert_eq!(received, phase);
                    input_ns
                } else {
                    let [ContentTouch { phase: received, time, .. }] = content(&actions)[..]
                        else { panic!("expected content touch") };
                    assert_eq!(received, phase);
                    assert_eq!(time.receipt_ns, receipt_ms * 1_000_000);
                    time.event_ns
                };
                timestamps.push(timestamp);
            }
            assert_eq!(timestamps[3] - timestamps[0], 90_000_000, "two-finger chord at x={x}");
        }
    }

    #[test]
    fn the_second_tap_on_a_control_that_went_away_leaves_no_mark_but_a_stroke_there_does() {
        const MS: u64 = 1_000_000;
        #[derive(Clone, Copy, Debug)]
        enum Device { Mouse, Pen, Finger }
        let phases = |f: &mut RouterFixture, device, phase, pos: [f32; 2], ns| -> Vec<PointerPhase> {
            let time = InputTimestamp::same(ns);
            let actions = match device {
                Device::Mouse => {
                    let modifiers = KeyModifiers::default();
                    let mut actions = f.send(RouterInput::PointerMove { buttons: None, position_logical: pos, scale: 1.0, modifiers, time });
                    if phase != PointerPhase::Move {
                        actions.extend(f.send(RouterInput::PointerButton {
                            button: MouseButton::Primary, pressed: phase == PointerPhase::Down, scale: 1.0, modifiers, press_grant: None, time,
                        }));
                    }
                    actions
                }
                Device::Finger => f.send(RouterInput::Touch {
                    scale: 1.0, contacts: vec![TouchInput { slot: 1, phase, position_logical: Some(pos), press_grant: None, time }],
                }),
                Device::Pen => {
                    let phase = match phase { PointerPhase::Down => PenPhase::Down, PointerPhase::Move => PenPhase::Move, _ => PenPhase::Up };
                    let batch = test_batch_with(f.normalizers.entry(9).or_default(), 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(phase, pos, ns)]);
                    f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
                }
            };
            actions.iter().flat_map(|action| match action {
                RouterAction::ContentPointer { phase, .. } => vec![*phase],
                RouterAction::ContentTouch(touches) => touches.iter().map(|touch| touch.phase).collect(),
                RouterAction::ContentContact { batch, .. } => batch.samples().iter().map(|sample| match sample.phase {
                    PenPhase::Down => PointerPhase::Down,
                    PenPhase::Up => PointerPhase::Up,
                    PenPhase::Cancel => PointerPhase::Cancel,
                    PenPhase::Move | PenPhase::Hover => PointerPhase::Move,
                }).collect(),
                _ => Vec::new(),
            }).collect()
        };
        let (thumbnail, second) = ([100.0, 200.0], [102.0, 201.0]);
        let popover = ctk_scene::SurfaceId::popover(7);
        let whole = &[PointerPhase::Down, PointerPhase::Up][..];
        for device in [Device::Mouse, Device::Pen, Device::Finger] {
            for (case, first, at, start, stroke, held, reached) in [
                ("a double tap", thumbnail, second, 85, false, 15, &[][..]),
                ("a stroke", thumbnail, second, 85, true, 15, whole),
                ("a long press", thumbnail, second, 85, false, 600, whole),
                ("a tap after a pause", thumbnail, second, 900, false, 15, whole),
                ("a tap somewhere else", thumbnail, [180.0, 200.0], 85, false, 15, whole),
                ("two taps on the canvas", [500.0, 200.0], [502.0, 201.0], 85, false, 15, whole),
            ] {
                let mut f = RouterFixture::new();
                let opened = 1_000 * MS;
                phases(&mut f, device, PointerPhase::Down, first, opened);
                phases(&mut f, device, PointerPhase::Up, first, opened + 5 * MS);
                f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
                let down = opened + (5 + start) * MS;
                let mut routed = phases(&mut f, device, PointerPhase::Down, at, down);
                if stroke {
                    routed.extend(phases(&mut f, device, PointerPhase::Move, [at[0] + 40.0, at[1]], down + 5 * MS));
                    routed.extend(phases(&mut f, device, PointerPhase::Move, at, down + 10 * MS));
                }
                routed.extend(phases(&mut f, device, PointerPhase::Up, at, down + held * MS));
                routed.retain(|phase| *phase != PointerPhase::Move);
                assert_eq!(routed, reached, "{device:?}: {case}");
            }
            let held = || {
                let mut f = RouterFixture::new();
                phases(&mut f, device, PointerPhase::Down, thumbnail, 1_000 * MS);
                phases(&mut f, device, PointerPhase::Up, thumbnail, 1_005 * MS);
                f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
                assert_eq!(phases(&mut f, device, PointerPhase::Down, second, 1_090 * MS), [], "{device:?}: the second tap waits");
                f
            };
            for live in [vec![popover], Vec::new()] {
                let mut f = RouterFixture::new();
                let mut painted = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
                let body = painted.push(Rect::new(80.0, 180.0, 120.0, 80.0), true, None);
                painted.set_surface(body, Some(popover));
                f.shared.ui.publish_presented_hits(1, painted.build().with_surfaces(
                    Arc::from([ctk_scene::SurfaceEntry::new(popover, ctk_scene::SurfacePreset::POPUP_MODAL)]), 8.0,
                ));
                f.shared.ui.set_live_surfaces(live.clone());
                phases(&mut f, device, PointerPhase::Down, thumbnail, 1_000 * MS);
                phases(&mut f, device, PointerPhase::Up, thumbnail, 1_005 * MS);
                f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
                let mut routed = phases(&mut f, device, PointerPhase::Down, second, 1_090 * MS);
                routed.extend(phases(&mut f, device, PointerPhase::Up, second, 1_105 * MS));
                assert_eq!(routed, [], "{device:?}: a double tap on a painted popover, live {live:?}");
            }
            let mut f = held();
            assert!(matches!(f.send(RouterInput::Scroll {
                position_logical: Some([500.0, 200.0]), scale: 1.0, motion: ScrollMotion::wheel([0, 120]), modifiers: KeyModifiers::default(), time_ns: 1_092 * MS,
            }).as_slice(), [RouterAction::ContentScroll(_), ..]), "{device:?}: scrolling goes on meanwhile");
            f.router.end_contacts_for_turn(1_095 * MS, |_| {});
            phases(&mut f, device, PointerPhase::Up, second, 1_100 * MS);
            let mut next = phases(&mut f, device, PointerPhase::Down, [600.0, 400.0], 2_000 * MS);
            next.extend(phases(&mut f, device, PointerPhase::Up, [600.0, 400.0], 2_015 * MS));
            next.retain(|phase| *phase != PointerPhase::Move);
            assert_eq!(next, whole, "{device:?}: nothing is left over after the screen turned");

            let mut f = held();
            let due = f.router.next_deadline_ns().expect("a held press has a deadline");
            assert_eq!(f.send(RouterInput::Tick { time_ns: due - 1 }).len(), 0);
            assert_eq!(f.send(RouterInput::Tick { time_ns: due }).len(), 1, "{device:?}: a press that rests reaches the canvas");
            assert_eq!(f.router.next_deadline_ns(), None);
            assert_eq!(phases(&mut f, device, PointerPhase::Up, second, due + MS).last(), Some(&PointerPhase::Up), "{device:?}");
        }
        let click = |f: &mut RouterFixture, button, pos: [f32; 2], ms: u64| {
            f.send(RouterInput::PointerMove { buttons: None, position_logical: pos, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(ms * MS) });
            [true, false].into_iter().flat_map(|pressed| f.send(RouterInput::PointerButton {
                button, pressed, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(ms * MS),
            })).filter(|action| matches!(action, RouterAction::ContentPointer { .. })).count()
        };
        let mut f = RouterFixture::new();
        click(&mut f, MouseButton::Primary, thumbnail, 1_000);
        f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build().with_surfaces(
            Arc::from([ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::popover(3), ctk_scene::SurfacePreset::POPUP_MODAL)]),
            8.0,
        ));
        assert_eq!(click(&mut f, MouseButton::Primary, second, 1_090), 0, "the click closes the popup");
        f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(click(&mut f, MouseButton::Secondary, second, 1_180), 2, "a right-click there reaches the canvas");
        let finger = |slot, phase, pos, ms| TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ms * MS) };
        let mut f = RouterFixture::new();
        f.send(RouterInput::Touch { scale: 1.0, contacts: vec![finger(1, PointerPhase::Down, thumbnail, 1_000)] });
        f.send(RouterInput::Touch { scale: 1.0, contacts: vec![finger(1, PointerPhase::Up, thumbnail, 1_005)] });
        f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.send(RouterInput::Touch { scale: 1.0, contacts: vec![finger(1, PointerPhase::Down, second, 1_090)] }).len(), 0);
        let both: Vec<_> = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![finger(2, PointerPhase::Down, [300.0, 200.0], 1_100)] }).into_iter()
            .filter_map(|action| match action { RouterAction::ContentTouch(touches) => Some(touches), _ => None }).flatten().map(|touch| touch.phase).collect();
        assert_eq!(both, [PointerPhase::Down, PointerPhase::Down], "two fingers move the canvas at once");
    }

    #[test]
    fn nonmodal_transient_dismisses_before_original_granted_down_for_each_source() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();
        let opener_key = ctk_scene::SteerKey::hashed(1, b"test-nonmodal-opener");
        let publish = |f: &mut RouterFixture, generation| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            b.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
            let opener = b.push(Rect::new(20.0, 20.0, 40.0, 80.0), true, None);
            b.set_steer(opener, Some(opener_key));
            let body = b.push(Rect::new(62.0, 20.0, 100.0, 100.0), true, None);
            let id = ctk_scene::SurfaceId::popover(generation);
            b.set_surface(body, Some(id));
            let regions = b.build().with_surfaces(
                Arc::from([ctk_scene::SurfaceEntry::new(id, ctk_scene::SurfacePreset::POPUP_PASS_THROUGH)
                    .with_steered_by(ctk_scene::SteerKeys::one(opener_key))]),
                8.0,
            );
            f.shared.ui.publish_presented_hits(generation, regions);
        };
        publish(&mut f, 10);
        f.send(pointer_enter([250.0, 80.0]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([250.0, 80.0]), .. }));
        assert!(f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
            press_grant: Some(test_grant(42)), time: InputTimestamp::same(20),
        }).is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::SurfacesDismissed { ids, input_ns: 20, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(10)]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer {
            phase: PointerPhase::Down, presentation: Some(ref receipt), press_grant: Some(ref grant), ..
        } if receipt.scene_seq == 10 && grant.serial() == Some(42)));
        assert!(f.ui_rx.try_recv().is_err());
        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
            press_grant: None, time: InputTimestamp::same(21),
        });
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Up, .. }));
        assert!(f.ui_rx.try_recv().is_err());

        publish(&mut f, 11);
        let touch = |phase, position_logical, ns| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 1, phase, position_logical: Some(position_logical), press_grant: None, time: InputTimestamp::same(ns) }] };
        assert!(matches!(content(&f.send(touch(PointerPhase::Down, [500.0, 80.0], 30))).as_slice(),
            [ContentTouch { phase: PointerPhase::Down, .. }]));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(matches!(content(&f.send(touch(PointerPhase::Move, [30.0, 80.0], 31))).as_slice(),
            [ContentTouch { phase: PointerPhase::Move, .. }]));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(matches!(content(&f.send(touch(PointerPhase::Up, [30.0, 80.0], 32))).as_slice(),
            [ContentTouch { phase: PointerPhase::Up, .. }]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::SurfacesDismissed { ids, input_ns: 32, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(11)]));
        assert!(f.ui_rx.try_recv().is_err());

        publish(&mut f, 12);
        assert_eq!(f.pen(9, PenPhase::Down, [500.0, 80.0], 40), (true, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(9, PenPhase::Move, [30.0, 80.0], 41), (true, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(9, PenPhase::Up, [30.0, 80.0], 42), (true, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::SurfacesDismissed { ids, input_ns: 42, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(12)]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { source: Some(PointerSource::Pen { tool_id: 9 }), .. }));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(9, PenPhase::Down, [500.0, 80.0], 43), (true, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: None, source: Some(PointerSource::Pen { tool_id: 9 }), ..
        }));
        assert!(f.ui_rx.try_recv().is_err(), "stale presented generation must not dismiss twice");
        assert_eq!(f.pen(9, PenPhase::Up, [500.0, 80.0], 44), (true, vec![]));
        assert!(f.ui_rx.try_recv().is_err(), "stale presented generation must not dismiss twice at lift");
    }

    #[test]
    fn entering_the_window_hovers_what_is_under_the_pointer_without_motion() {
        let modifiers = KeyModifiers { shift: true, ..Default::default() };
        let source = PointerSource::Mouse { button: MouseButton::Primary };
        let time = InputTimestamp::new(10, 11);
        for at in [[100.0, 400.0], [500.0, 400.0]] {
            let mut f = RouterFixture::new();
            let actions = f.send(RouterInput::PointerEnter { position_logical: at, scale: 2.0, modifiers, time });
            assert_eq!(f.shared.shell.hover_sample(), Some(PointerHoverSample { pos: at, source, modifiers }));
            let ui: Vec<_> = f.ui_rx.try_iter().collect();
            if at[0] < 300.0 {
                assert!(matches!(ui.as_slice(), [ShellUiMsg::PointerHover { position_logical: Some(pos), source: Some(PointerSource::Mouse { .. }), input_ns: 10, .. }] if *pos == at),
                    "entering over a control hovers it at once");
                assert!(actions.is_empty());
            } else {
                assert!(ui.is_empty(), "the canvas hover sends no UI work");
                assert_eq!(actions, [RouterAction::ContentPointerHover(Some(([1000.0, 800.0], 11)))], "entering over the canvas shows its hover at once");
            }
        }
    }

    #[test]
    fn canvas_hover_sample_survives_without_ui_messages_and_is_cleared_during_content_contact() {
        let mut f = RouterFixture::new();
        let modifiers = KeyModifiers { shift: true, ..Default::default() };
        let source = PointerSource::Mouse { button: MouseButton::Primary };
        let pos = [500., 300.];
        f.send(RouterInput::PointerMove { buttons: None, position_logical: pos, scale: 1., modifiers, time: InputTimestamp::same(1) });
        assert_eq!(f.shared.shell.hover_sample(), Some(PointerHoverSample { pos, source, modifiers }));
        assert!(f.ui_rx.try_recv().is_err(), "quiet canvas hover retains input without UI work");
        let button = |pressed, now_ns| RouterInput::PointerButton {
            button: MouseButton::Primary, pressed, scale: 1., modifiers, press_grant: None,
            time: InputTimestamp::same(now_ns),
        };
        assert!(matches!(f.send(button(true, 2)).as_slice(), [RouterAction::ContentPointer { phase: PointerPhase::Down, .. }]));
        assert!(f.shared.shell.hover_sample().is_none());
        for i in 3..=20 {
            f.send(RouterInput::PointerMove { buttons: None, position_logical: [100., 100.], scale: 1., modifiers, time: InputTimestamp::same(i) });
            assert!(f.shared.shell.hover_sample().is_none());
            assert!(f.ui_rx.try_recv().is_err(), "canvas capture must not synthesize hover");
        }
        f.send(button(false, 21));
        assert_eq!(f.shared.shell.hover_sample(), Some(PointerHoverSample { pos: [100., 100.], source, modifiers }));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: Some([100., 100.]), source: Some(PointerSource::Mouse { .. }), input_ns: 21, ..
        }), "a stroke released over chrome takes the chrome cursor at once");
        assert!(f.ui_rx.try_recv().is_err());
        f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 22 });
        assert!(f.shared.shell.hover_sample().is_none());
    }

    #[test]
    fn native_leave_only_withdraws_its_current_content_hover() {
        let mut f = RouterFixture::new();
        let canvas = [500.,300.];
        let mouse = |pos| RouterInput::PointerMove { buttons: None, position_logical: pos, scale: 1., modifiers: KeyModifiers::default(), time: InputTimestamp::same(10) };
        let leave_pen = |f: &mut RouterFixture, tool| {
            let mut actions = Vec::new();
            f.router.pen_leave(tool, 20, false, |action| actions.push(action));
            actions
        };
        assert!(f.pen(7, PenPhase::Hover, canvas, 1).0);
        f.send(mouse(canvas));
        assert!(leave_pen(&mut f, 7).is_empty());
        assert_eq!(f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 21 }), [RouterAction::ContentPointerHover(None)]);
        assert!(f.pen(7, PenPhase::Hover, canvas, 22).0);
        assert!(f.pen(8, PenPhase::Hover, canvas, 23).0);
        assert!(f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 24 }).is_empty());
        assert!(leave_pen(&mut f, 7).is_empty());
        assert_eq!(leave_pen(&mut f, 8), [RouterAction::ContentPointerHover(None)]);
        f.send(mouse(canvas));
        f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 1);
        assert_eq!(f.send(mouse([120.0, 60.0])), [RouterAction::ContentPointerHover(None)]);
        assert!(f.send(mouse([125.0, 65.0])).is_empty());
    }

    #[test]
    fn a_finger_stays_on_the_menu_it_went_down_on_and_drops_when_the_menu_is_replaced() {
        let mut f = RouterFixture::new();
        f.publish_menu(3, Rect::new(100.0, 40.0, 120.0, 100.0), 10);
        let sample = |slot, phase, position_logical, ns| RouterInput::TouchSample { scale: 1.0, contact: TouchInput {
            slot, phase, position_logical, press_grant: None, time: InputTimestamp::same(ns),
        } };
        f.send(sample(1, PointerPhase::Down, Some([110.0, 82.0]), 10));
        f.send(RouterInput::TouchFrame);
        f.send(pointer_enter([110.0, 50.0]));
        f.send(sample(1, PointerPhase::Up, None, 20));
        f.send(RouterInput::TouchFrame);
        f.send(sample(2, PointerPhase::Down, Some([110.0, 110.0]), 30));
        f.send(RouterInput::TouchFrame);
        f.publish_menu(4, Rect::new(100.0, 40.0, 120.0, 100.0), 11);
        f.send(sample(2, PointerPhase::Up, None, 40));
        f.send(RouterInput::TouchFrame);
        let gestures: Vec<_> = f.ui_rx.try_iter().filter_map(|msg| match msg {
            ShellUiMsg::MenuGesture { generation, rows_id, gesture: PopupGesture::Touch { phase, pos, .. }, .. } => Some((generation, rows_id, phase, pos)),
            ShellUiMsg::Pointer { source: PointerSource::Touch { .. }, .. } => panic!("a finger on a menu reached the window"),
            _ => None,
        }).collect();
        assert_eq!(gestures, [(3, 10, PointerPhase::Down, [110.0, 82.0]), (3, 10, PointerPhase::Up, [110.0, 82.0]), (3, 10, PointerPhase::Down, [110.0, 110.0])],
            "each lift reaches the row its finger pressed, and a lift whose menu was replaced reaches no menu");
    }

    #[test]
    fn each_device_keeps_a_hover_sample_only_while_it_hovers_and_touch_never_hovers() {
        let modifiers = KeyModifiers::default();
        let time = |ns| InputTimestamp::same(ns);
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let pen = PointerSource::Pen { tool_id: 7 };
        let touch = |phase, ns| RouterInput::TouchSample { scale: 1.0, contact: TouchInput {
            slot: 1, phase, position_logical: (phase == PointerPhase::Down).then_some([500.0, 400.0]), press_grant: None, time: time(ns),
        } };
        for (chrome, at) in [("canvas", [500.0, 400.0]), ("chrome", [100.0, 400.0])] {
            let mut f = RouterFixture::new();
            let sample = |f: &RouterFixture| f.shared.shell.hover_sample().map(|sample| (sample.source, sample.pos));
            f.send(RouterInput::PointerMove { buttons: None, position_logical: at, scale: 1.0, modifiers, time: time(1) });
            assert_eq!(sample(&f), Some((mouse, at)), "{chrome}: the mouse hovers where it moved");
            f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 2 });
            assert_eq!(sample(&f), None, "{chrome}: the mouse sample ends at leave");
            f.pen(7, PenPhase::Hover, at, 3);
            assert_eq!(sample(&f), Some((pen, at)), "{chrome}: a hovering pen has a sample");
            f.send(RouterInput::ContactLeave { contact: 7, time_ns: 4 });
            assert_eq!(sample(&f), None, "{chrome}: the pen sample ends at proximity-out");
            f.send(RouterInput::PointerMove { buttons: None, position_logical: at, scale: 1.0, modifiers, time: time(5) });
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                f.send(touch(phase, 6));
                f.send(RouterInput::TouchFrame);
                assert_eq!(sample(&f), None, "{chrome}: a finger leaves no hover, and its contact ends the mouse's");
            }
        }
    }

    #[test]
    fn a_leave_during_a_mouse_capture_cancels_it_and_the_later_release_activates_nothing() {
        let modifiers = KeyModifiers::default();
        for (name, at, is_ui) in [
            ("a header press handed to the compositor's move", [100.0, 20.0], true),
            ("a canvas stroke", [500.0, 500.0], false),
        ] {
            let mut f = RouterFixture::new();
            let button = |pressed, ns| RouterInput::PointerButton {
                button: MouseButton::Primary, pressed, scale: 1.0, modifiers, press_grant: None, time: InputTimestamp::same(ns),
            };
            f.send(RouterInput::PointerMove { buttons: None, position_logical: at, scale: 1.0, modifiers, time: InputTimestamp::same(10) });
            f.send(button(true, 20));
            f.ui_rx.try_iter().for_each(drop);
            let left = f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 30 });
            let ui: Vec<_> = f.ui_rx.try_iter().filter_map(|msg| match msg {
                ShellUiMsg::Pointer { phase, window_leave, .. } => Some((phase, window_leave)),
                _ => None,
            }).collect();
            let content: Vec<_> = left.iter().filter_map(|action| match action {
                RouterAction::ContentPointer { phase, .. } => Some(*phase),
                _ => None,
            }).collect();
            if is_ui {
                assert_eq!(ui, [(PointerPhase::Cancel, true)], "{name}: UI leave sends a window-leave cancel");
                assert!(content.is_empty(), "{name}");
            } else {
                assert!(ui.is_empty(), "{name}");
                assert_eq!(content, [PointerPhase::Cancel], "{name}: canvas leave sends a cancel");
            }
            assert!(!f.router.has_pointer_capture(), "{name}");
            f.send(pointer_enter(at));
            let released = f.send(button(false, 40));
            assert!(!released.iter().any(|action| matches!(action, RouterAction::ContentPointer { .. })), "{name}: the later release reaches nothing");
            assert!(!f.ui_rx.try_iter().any(|msg| matches!(msg, ShellUiMsg::Pointer { .. })), "{name}: the later release activates nothing");
        }
        let mut f = RouterFixture::new();
        f.send(RouterInput::PointerMove { buttons: None, position_logical: [100.0, 20.0], scale: 1.0, modifiers, time: InputTimestamp::same(10) });
        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers, press_grant: None, time: InputTimestamp::same(20),
        });
        f.ui_rx.try_iter().for_each(drop);
        f.send(RouterInput::PointerCancel { scale: 1.0, time: InputTimestamp::same(30) });
        let cancelled: Vec<_> = f.ui_rx.try_iter().filter_map(|msg| match msg {
            ShellUiMsg::Pointer { phase, window_leave, .. } => Some((phase, window_leave)),
            _ => None,
        }).collect();
        assert_eq!(cancelled, [(PointerPhase::Cancel, false)], "PointerCancel is not marked as a window leave");
    }

    #[test]
    fn a_press_of_a_button_already_held_ends_the_press_whose_release_was_lost() {
        let modifiers = KeyModifiers::default();
        for (name, at) in [("a header button", [100.0, 20.0]), ("a canvas stroke", [500.0, 500.0])] {
            let mut f = RouterFixture::new();
            let button = |pressed, ns| RouterInput::PointerButton {
                button: MouseButton::Primary, pressed, scale: 1.0, modifiers, press_grant: None, time: InputTimestamp::same(ns),
            };
            f.send(RouterInput::PointerMove { buttons: None, position_logical: at, scale: 1.0, modifiers, time: InputTimestamp::same(10) });
            f.send(button(true, 20));
            f.ui_rx.try_iter().for_each(drop);
            let again = f.send(button(true, 40));
            let ui: Vec<_> = f.ui_rx.try_iter().filter_map(|msg| match msg {
                ShellUiMsg::Pointer { phase, .. } => Some(phase),
                _ => None,
            }).collect();
            let content: Vec<_> = again.iter().filter_map(|action| match action {
                RouterAction::ContentPointer { phase, .. } => Some(*phase),
                _ => None,
            }).collect();
            assert_eq!([ui, content].concat(), [PointerPhase::Cancel, PointerPhase::Down], "{name}: the lost press ends once and the new one lands");
            assert!(f.router.has_pointer_capture(), "{name}");
        }
    }

    #[test]
    fn a_pointer_on_a_menu_leaves_the_window_with_no_hover() {
        let modifiers = KeyModifiers::default();
        for at in [[100.0, 400.0], [500.0, 400.0]] {
            let mut f = RouterFixture::new();
            f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 1);
            f.send(RouterInput::PointerMove { buttons: None, position_logical: at, scale: 1.0, modifiers, time: InputTimestamp::same(10) });
            assert!(f.shared.window_hover().is_some());
            f.send(RouterInput::PointerMove { buttons: None, position_logical: [120.0, 60.0], scale: 1.0, modifiers, time: InputTimestamp::same(20) });
            assert!(f.shared.window_hover().is_none(), "from {at:?}: the window has no hover under the menu");
            assert!(!f.router.pointer_over_chrome && f.router.content_hover.is_none(), "from {at:?}: neither chrome nor canvas keeps the pointer");
        }
    }

    fn present_header(shared: &RuntimeCore, scene_seq: u64, height: f32) {
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(800.0, 600.0), 1.0);
        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let header = regions.push(Rect::new(0.0, 0.0, 800.0, height), true, None);
        regions.set_window_part(header, ctk_scene::WindowPart::Caption);
        scene.hit_regions = regions.build();
        shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
    }

    #[test]
    fn a_presented_header_of_a_new_height_reports_its_caption_band_once() {
        let f = RouterFixture::new();
        let reports = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&reports);
        f.shared.ui.on_caption_band_change(Arc::new(move || { counted.fetch_add(1, Ordering::SeqCst); }));
        let reported = || reports.load(Ordering::SeqCst);
        assert_eq!((f.router.caption_band(), reported()), (None, 0));
        present_header(&f.shared, 1, 32.0);
        assert_eq!((f.router.caption_band(), reported()), (Some(32.0), 1));
        present_header(&f.shared, 2, 32.0);
        assert_eq!(reported(), 1, "a new scene with the same header costs nothing");
        present_header(&f.shared, 3, 52.0);
        assert_eq!((f.router.caption_band(), reported()), (Some(52.0), 2));
    }

    #[test]
    fn a_flush_that_delivers_input_wakes_the_ui() {
        struct Wakes(std::sync::atomic::AtomicUsize);
        impl LoopWaker for Wakes {
            fn wake(&self) { self.0.fetch_add(1, Ordering::SeqCst); }
            fn wait_until(&self, _deadline_ns: Option<u64>) {}
        }
        let wakes = Arc::new(Wakes(Default::default()));
        let (ui_tx, ui_rx) = ctk_loop::channel::<crate::state::UiMsg<(), ()>>(wakes.clone());
        let shared = Arc::new(RuntimeCore::default());
        let mut chrome = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        chrome.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
        shared.ui.set_hit_regions(chrome.build());
        let mut router = InputRouter::new(shared, CompSender::new(mpsc::channel().0, Arc::new(NoopWaker)), ShellUiSender::from_ui_tx(ui_tx));
        let tap = |phase, position_logical, ns| RouterInput::TouchSample { scale: 1.0, contact: TouchInput {
            slot: 1, phase, position_logical, press_grant: None, time: InputTimestamp::same(ns),
        } };
        router.handle(tap(PointerPhase::Down, Some([100.0, 100.0]), 10), |_| {});
        router.handle(tap(PointerPhase::Up, None, 20), |_| {});
        assert_eq!((wakes.0.load(Ordering::SeqCst), ui_rx.try_iter().count()), (0, 0), "samples wait for the end of their frame");
        router.handle(RouterInput::TouchFrame, |_| {});
        assert_eq!(ui_rx.try_iter().count(), 2);
        assert!(wakes.0.load(Ordering::SeqCst) >= 2, "every delivered sample wakes the UI");
    }

    #[test]
    fn a_move_without_the_held_button_ends_the_contact_where_it_last_was() {
        let mut f = RouterFixture::new();
        let (canvas, modifiers) = ([500.0, 500.0], KeyModifiers::default());
        let held = Some(MouseButtons(0b1));
        let pointer = |actions: &[RouterAction]| actions.iter().filter_map(|action| match action {
            RouterAction::ContentPointer { phase, position_physical, .. } => Some((*phase, *position_physical)),
            _ => None,
        }).collect::<Vec<_>>();
        f.send(RouterInput::PointerMove { buttons: None, position_logical: canvas, scale: 1.0, modifiers, time: InputTimestamp::same(5) });
        let press = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers, press_grant: None, time: InputTimestamp::same(10),
        });
        assert_eq!(pointer(&press), [(PointerPhase::Down, canvas)]);
        let drag = f.send(RouterInput::PointerMove { buttons: held, position_logical: [510.0, 500.0], scale: 1.0, modifiers, time: InputTimestamp::same(20) });
        assert_eq!(pointer(&drag), [(PointerPhase::Move, [510.0, 500.0])]);
        let lost_release = f.send(RouterInput::PointerMove {
            buttons: Some(MouseButtons(0)), position_logical: [1400.0, 20.0], scale: 1.0, modifiers, time: InputTimestamp::same(30),
        });
        assert_eq!(pointer(&lost_release), [(PointerPhase::Up, [510.0, 500.0])], "the contact ends at its last position and never samples the far one");
        assert!(!f.router.has_pointer_capture());
        let later = f.send(RouterInput::PointerMove { buttons: Some(MouseButtons(0)), position_logical: canvas, scale: 1.0, modifiers, time: InputTimestamp::same(40) });
        assert!(pointer(&later).is_empty(), "a hover is not a contact");
    }

    #[test]
    fn a_buffered_touch_frame_routes_before_a_later_input_from_another_source() {
        let mut f = RouterFixture::new();
        let (canvas, modifiers) = ([500.0, 500.0], KeyModifiers::default());
        f.send(RouterInput::PointerMove { buttons: None, position_logical: canvas, scale: 1.0, modifiers, time: InputTimestamp::same(5) });
        f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 1);
        let down = TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some(canvas), press_grant: None, time: InputTimestamp::same(10) };
        let up = TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some(canvas), press_grant: None, time: InputTimestamp::same(15) };
        assert!(f.send(RouterInput::TouchSample { scale: 1.0, contact: down }).is_empty(), "a touch sample waits for its frame");
        assert!(f.send(RouterInput::TouchSample { scale: 1.0, contact: up }).is_empty(), "a touch sample waits for its frame");
        let press = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers, press_grant: None, time: InputTimestamp::same(20),
        });
        assert!(f.ui_rx.try_iter().any(|msg| matches!(msg, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::menu(9)])),
            "the earlier touch dismisses the menu");
        assert!(press.iter().any(|action| matches!(action, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
            "the later mouse press reaches the canvas once the menu is dismissed: {press:?}");
        assert!(f.send(RouterInput::TouchFrame).is_empty(), "the frame was already delivered");
    }

    #[test]
    fn a_buffered_touch_frame_ends_before_the_router_hit_tests_or_acts_on_a_later_input() {
        use crate::services::{DataKinds, DropFeedback};
        let modifiers = KeyModifiers::default();
        let time = InputTimestamp::same(30);
        let key = |key| RouterInput::Key { key, time_ns: 30 };
        let press = ctk::KeyEvent::Press { key: ctk::KeyPress { keysym: 0x61, utf8: "a".into(), modifiers }, phase: ctk::KeyPhase::Down(None) };
        let drop = |phase| RouterInput::Drop(DropInput {
            phase, position_logical: [500.0, 500.0], kinds: DataKinds::FILES, payload: None, feedback: DropFeedback::default(), time_ns: 30,
        });
        let pen = |phase| {
            let mut normalizer = ContactNormalizer::new();
            RouterInput::Contact(ContactInput {
                batch: test_batch_with(&mut normalizer, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(phase, [500.0, 500.0], 30)]),
                scale: 1.0,
                modifiers,
                press_grant: None,
            })
        };
        let other_touch = TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([600.0, 500.0]), press_grant: None, time };
        let sideways = ScrollMotion::pixels(ScrollSource::Wheel, [12.0, 0.0]);
        let button = |button, pressed| RouterInput::PointerButton { button, pressed, scale: 1.0, modifiers, press_grant: None, time };
        let held: Vec<(&str, RouterInput)> = vec![
            ("a middle release the primary capture ignores", button(MouseButton::Middle, false)),
            ("a secondary press the primary capture ignores", button(MouseButton::Secondary, true)),
        ];
        for (name, input) in held {
            let mut f = RouterFixture::new();
            f.send(RouterInput::PointerMove { buttons: None, position_logical: [500.0, 500.0], scale: 1.0, modifiers, time });
            f.send(button(MouseButton::Primary, true));
            let down = TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([400.0, 500.0]), press_grant: None, time: InputTimestamp::same(10) };
            f.send(RouterInput::TouchSample { scale: 1.0, contact: down });
            assert!(!f.send(input).iter().any(|action| matches!(action, RouterAction::ContentTouch(_))), "{name} keeps the held touch frame");
            f.send(RouterInput::TouchCancelAll { scale: 1.0, time });
            assert!(f.send(RouterInput::TouchFrame).is_empty(), "{name}: the cancel in the same batch drops the held tap");
        }
        let cases: Vec<(&str, bool, RouterInput, bool)> = vec![
            ("a sideways wheel on a live menu", true, RouterInput::Scroll {
                position_logical: Some([120.0, 60.0]), scale: 1.0, motion: sideways, modifiers, time_ns: 30,
            }, false),
            ("pen contact", false, pen(PenPhase::Down), true),
            ("pen leave", false, RouterInput::ContactLeave { contact: 9, time_ns: 30 }, false),
            ("pointer enter", false, pointer_enter([500.0, 500.0]), true),
            ("pointer enter on a live menu", true, pointer_enter([120.0, 60.0]), true),
            ("pointer motion", false, RouterInput::PointerMove { buttons: None, position_logical: [500.0, 500.0], scale: 1.0, modifiers, time }, true),
            ("pointer leave", false, RouterInput::PointerLeave { scale: 1.0, time_ns: 30 }, false),
            ("pointer cancel", false, RouterInput::PointerCancel { scale: 1.0, time }, false),
            ("pointer button", false, RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers, press_grant: None, time }, true),
            ("scroll", false, RouterInput::Scroll {
                position_logical: Some([500.0, 500.0]), scale: 1.0, motion: ScrollMotion::pixels(ScrollSource::Wheel, [0.0, 10.0]), modifiers, time_ns: 30,
            }, true),
            ("unbuffered touch", false, RouterInput::Touch { scale: 1.0, contacts: vec![other_touch] }, true),
            ("touch frame", false, RouterInput::TouchFrame, true),
            ("pinch", false, RouterInput::Pinch {
                phase: GesturePhase::Begin, origin_logical: Some([500.0, 500.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: 30, explicit_end: true,
            }, true),
            ("key press", false, key(press), true),
            ("key release", false, key(ctk::KeyEvent::End(ctk::KeyEnd::Released(0x61))), true),
            ("keyboard leave", false, key(ctk::KeyEvent::End(ctk::KeyEnd::Cancel)), false),
            ("modifiers", false, key(ctk::KeyEvent::Modifiers(KeyModifiers { shift: true, ..modifiers })), false),
            ("text input", false, RouterInput::Ime { ime: ImeEvent { commit: Some("a".into()), ..ImeEvent::default() }, time_ns: 30 }, true),
            ("drag enter", false, drop(DropPhase::Enter), true),
            ("drag motion", false, drop(DropPhase::Move), true),
            ("drop", false, drop(DropPhase::Drop), true),
            ("drag leave", false, drop(DropPhase::Leave), false),
        ];
        for (name, live_menu, input, ends) in cases {
            let mut f = RouterFixture::new();
            if live_menu { f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 1); }
            let down = TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([400.0, 500.0]), press_grant: None, time: InputTimestamp::same(10) };
            f.send(RouterInput::TouchSample { scale: 1.0, contact: down });
            f.send(input);
            assert_eq!(f.router.pending_touch.is_empty(), ends, "{name} {} the held touch frame", if ends { "ends" } else { "keeps" });
        }
        let mut f = RouterFixture::new();
        let down = TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([400.0, 500.0]), press_grant: None, time: InputTimestamp::same(10) };
        f.send(RouterInput::TouchSample { scale: 1.0, contact: down });
        let cancelled = f.send(RouterInput::TouchCancelAll { scale: 1.0, time });
        assert!(!cancelled.iter().any(|action| matches!(action, RouterAction::ContentTouch(contacts) if contacts.iter().any(|c| c.phase == PointerPhase::Down))),
            "touch cancellation never delivers the held down");
        assert!(f.send(RouterInput::TouchFrame).is_empty(), "touch cancellation drops the held samples");
    }

    #[test]
    fn stationary_chrome_retirement_clears_hover_once_before_content_stroke() {
        let mut f = RouterFixture::new();
        let modifiers = KeyModifiers::default();
        f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: [100.0, 100.0], scale: 1.0, modifiers, time: InputTimestamp::same(10),
        });
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: Some([100.0, 100.0]), ..
        }));
        f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        let down = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers,
            press_grant: None, time: InputTimestamp::same(20),
        });
        assert!(matches!(down.as_slice(), [RouterAction::ContentPointer { phase: PointerPhase::Down, .. }]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: None, source: Some(PointerSource::Mouse { .. }), input_ns: 20, ..
        }));
        for i in 1..=10 {
            let moves = f.send(RouterInput::PointerMove {
                buttons: None,
                position_logical: [100.0 + i as f32, 100.0], scale: 1.0, modifiers, time: InputTimestamp::same(20 + i),
            });
            assert!(matches!(moves.as_slice(), [RouterAction::ContentPointer { phase: PointerPhase::Move, .. }]));
            assert!(f.ui_rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_presented_content_gesture_requires_an_uncontested_touch_outside_widgets() {
        #[derive(Debug)]
        struct Band;
        impl ctk::pointer::ContentGestureRegion for Band {
            fn content_revision(&self, p: [f32; 2]) -> Option<u64> { (280.0..=336.0).contains(&p[0]).then_some(42) }
        }
        let mut f = RouterFixture::new();
        let mut presented = (*f.shared.ui.presented_hits.load_full()).clone();
        presented.content_gesture = Some(Arc::new(Band));
        f.shared.ui.presented_hits.store(Arc::new(presented));
        let touch = |slot, phase, x| RouterInput::Touch { scale: 1., contacts: vec![TouchInput { slot, phase, position_logical: Some([x, 200.]), press_grant: None, time: InputTimestamp::same(1) }] };
        use PointerPhase::{Down, Move, Up};
        let is_candidate = |actions: Vec<RouterAction>| match content(&actions).as_slice() {
            [ContentTouch { route, .. }] => *route == ContactRoute::SingleGesture(42),
            got => panic!("expected one content contact, got {got:?}"),
        };
        assert!(is_candidate(f.send(touch(0, Down, 316.))));
        assert!(f.send(touch(1, Down, 290.)).is_empty());
        assert!(f.send(touch(1, Up, 290.)).is_empty());
        assert!(!is_candidate(f.send(touch(0, Move, 350.))));
        assert!(!is_candidate(f.send(touch(0, Up, 350.))));
        assert!(!is_candidate(f.send(touch(0, Down, 500.))));
        assert!(!is_candidate(f.send(touch(0, Move, 316.))));
        assert!(!is_candidate(f.send(touch(0, Up, 316.))));
        assert!(is_candidate(f.send(touch(0, Down, 316.))));
        assert!(is_candidate(f.send(touch(0, Up, 350.))));
        assert!(is_candidate(f.send(touch(2, Down, 320.))));
        let (pen_content, pen_actions) = f.pen(9, PenPhase::Down, [64., 150.], 2);
        assert!(!pen_content);
        assert!(matches!(content(&pen_actions).as_slice(), [ContentTouch { phase: PointerPhase::Cancel, .. }]));
        assert!(content(&f.send(touch(2, Move, 348.))).is_empty());
        assert!(content(&f.send(touch(2, Up, 348.))).is_empty());
        assert!(!f.pen(9, PenPhase::Up, [64., 150.], 3).0);
        f.ui_rx.try_iter().for_each(drop);
        let mut normalizer = ContactNormalizer::new();
        for (phase, x) in [(PenPhase::Down, 316.), (PenPhase::Move, 350.), (PenPhase::Up, 350.)] {
            let batch = test_batch_with(&mut normalizer, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(phase, [x, 200.], 4)]);
            let drawn = f.send(RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: KeyModifiers::default(), press_grant: None }));
            assert!(matches!(drawn.first(), Some(RouterAction::ContentContact { route: ContactRoute::Direct, .. })), "the pen draws in the touch edge reach: {drawn:?}");
        }
        assert!(!f.ui_rx.try_iter().any(|message| matches!(message, ShellUiMsg::Pointer { .. })));
    }

    #[test]
    fn pointer_touch_and_pen_preserve_capture_across_boundaries_and_release() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();

        assert!(
            f.send(RouterInput::PointerMove {
                buttons: None,
                position_logical: [100.0, 100.0],
                scale: 2.0,
                modifiers: mods,
                time: InputTimestamp::same(10),
            })
            .is_empty()
        );
        assert_eq!(
            *f.shared.telemetry.observed_pointer.lock().unwrap(),
            Some([100.0, 100.0])
        );
        assert_eq!(
            f.shared.telemetry.newest_ui_input_ns.load(Ordering::Acquire),
            10
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: Some([100.0, 100.0]),
                source: Some(PointerSource::Mouse {
                    button: MouseButton::Primary
                }),
                input_ns: 10,
                ..
            }
        ));

        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: true,
                scale: 2.0,
                modifiers: mods,
                press_grant: Some(test_grant(42)),
                time: InputTimestamp::same(20),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Mouse {
                    button: MouseButton::Primary
                },
                press_grant: Some(ref g),
                ..
            } if g.serial() == Some(42)
        ));

        assert!(
            f.send(RouterInput::PointerMove {
                buttons: None,
                position_logical: [500.0, 400.0],
                scale: 2.0,
                modifiers: mods,
                time: InputTimestamp::same(30),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                source: PointerSource::Mouse {
                    button: MouseButton::Primary
                },
                position_logical: [500.0, 400.0],
                press_grant: None,
                ..
            }
        ));

        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: false,
                scale: 2.0,
                modifiers: mods,
                press_grant: None,
                time: InputTimestamp::same(40),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Up,
                source: PointerSource::Mouse {
                    button: MouseButton::Primary
                },
                ..
            }
        ));

        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 2.0,
            modifiers: mods,
            press_grant: Some(test_grant(43)),
            time: InputTimestamp::new(50, 55),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Down,
                button: MouseButton::Primary,
                position_physical: [1000.0, 800.0],
                time: InputTimestamp::new(50, 55),
                dismiss_surfaces: Arc::default(),
            }]
        );
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: None, source: Some(PointerSource::Mouse { .. }), input_ns: 50, ..
        }));
        let actions = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: [40.0, 40.0],
            scale: 2.0,
            modifiers: mods,
            time: InputTimestamp::new(60, 65),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Move,
                button: MouseButton::Primary,
                position_physical: [80.0, 80.0],
                time: InputTimestamp::new(60, 65),
                dismiss_surfaces: Arc::default(),
            }]
        );
        assert!(f.ui_rx.try_recv().is_err());
        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 2.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::new(70, 75),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Up,
                button: MouseButton::Primary,
                position_physical: [80.0, 80.0],
                time: InputTimestamp::new(70, 75),
                dismiss_surfaces: Arc::default(),
            }, RouterAction::ContentPointerHover(None)]
        );
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: Some([40.0, 40.0]), source: Some(PointerSource::Mouse { .. }), input_ns: 70, ..
        }), "a canvas stroke released over chrome hovers the chrome");

        let leave = f.send(RouterInput::PointerLeave { scale: 1.0, time_ns: 80 });
        assert!(leave.is_empty(), "released canvas hover was already withdrawn");
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: None,
                source: Some(PointerSource::Mouse { .. }),
                input_ns: 80,
                ..
            }
        ));

        assert!(
            f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 0, phase: PointerPhase::Down, position_logical: Some([50.0, 50.0]), press_grant: Some(test_grant(51)), time: InputTimestamp::same(100) }] })
            .is_empty()
        );
        let ui_touch_id = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Pointer {
                source: PointerSource::Touch { id },
                phase: PointerPhase::Down,
                press_grant: Some(ref g),
                ..
            } if g.serial() == Some(51) => id,
            _ => panic!("expected touch pointer Down with grant"),
        };
        let content_down = f.send(RouterInput::Touch { scale: 1.5, contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([500.0, 500.0]), press_grant: None, time: InputTimestamp::same(105) }] });
        let content_touch_id = match content(&content_down).as_slice() {
            [ContentTouch {
                id,
                phase: PointerPhase::Down,
                position_physical,
                ..
            }] => {
                assert_eq!(*position_physical, [750.0, 750.0]);
                *id
            }
            other => panic!("unexpected actions: {other:?}"),
        };

        assert!(
            f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 0, phase: PointerPhase::Move, position_logical: Some([600.0, 600.0]), press_grant: None, time: InputTimestamp::same(110) }] })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                source: PointerSource::Touch { id },
                phase: PointerPhase::Move,
                position_logical: [600.0, 600.0],
                ..
            } if id == ui_touch_id
        ));

        let cancelled = f.send(RouterInput::TouchCancelAll {
            scale: 1.5,
            time: InputTimestamp::same(120),
        });
        assert_eq!(
            cancelled,
            vec![RouterAction::ContentTouch(vec![ContentTouch {
                id: content_touch_id,
                route: ContactRoute::Direct,
                phase: PointerPhase::Cancel,
                position_physical: [750.0, 750.0],
                time: InputTimestamp::same(120),
                cancel_reason: TouchCancelReason::Rollback,
                navigation_only: false,
                dismiss_surfaces: Arc::from([]),
            }])]
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                source: PointerSource::Touch { id },
                phase: PointerPhase::Cancel,
                position_logical: [600.0, 600.0],
                ..
            } if id == ui_touch_id
        ));

        let content_down = f.send(RouterInput::Touch { scale: 1.5, contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([500.0, 500.0]), press_grant: None, time: InputTimestamp::same(125) }] });
        let content_touch_id = match content(&content_down).as_slice() {
            [ContentTouch {
                id,
                phase: PointerPhase::Down,
                position_physical,
                ..
            }] => {
                assert_eq!(*position_physical, [750.0, 750.0]);
                *id
            }
            other => panic!("unexpected actions: {other:?}"),
        };
        let cancelled = f.send(RouterInput::TouchCancelAll {
            scale: 1.5,
            time: InputTimestamp::same(130),
        });
        assert_eq!(
            cancelled,
            vec![RouterAction::ContentTouch(vec![ContentTouch {
                id: content_touch_id,
                route: ContactRoute::Direct,
                phase: PointerPhase::Cancel,
                position_physical: [750.0, 750.0],
                time: InputTimestamp::same(130),
                cancel_reason: TouchCancelReason::Rollback,
                navigation_only: false,
                dismiss_surfaces: Arc::from([]),
            }])]
        );

        assert_eq!(f.pen(2, PenPhase::Down, [500.0, 500.0], 200), (true, vec![]));
        assert_eq!(f.pen(2, PenPhase::Move, [50.0, 50.0], 205), (true, vec![]));
        assert_eq!(f.pen(2, PenPhase::Up, [50.0, 50.0], 210), (true, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: Some([50.0, 50.0]), source: Some(PointerSource::Pen { tool_id: 2 }), input_ns: 210, ..
        }));
        assert!(f.ui_rx.try_recv().is_err());

        assert_eq!(f.pen(2, PenPhase::Down, [50.0, 50.0], 220), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Pen { tool_id: 2 },
                ..
            }
        ));
        assert_eq!(
            f.pen(2, PenPhase::Hover, [500.0, 500.0], 222),
            (false, vec![])
        );
        assert_eq!(f.pen(2, PenPhase::Move, [500.0, 500.0], 225), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                source: PointerSource::Pen { tool_id: 2 },
                position_logical: [500.0, 500.0],
                ..
            }
        ));
        let mut leave_actions = Vec::new();
        f.router.pen_leave(2, 228, false, |a| leave_actions.push(a));
        if let Some(normalizer) = f.normalizers.get_mut(&2) {
            normalizer.reset();
        }
        assert!(leave_actions.is_empty(), "chrome capture did not own a content hover");
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Cancel,
                source: PointerSource::Pen { tool_id: 2 },
                position_logical: [500.0, 500.0],
                ..
            }
        ));
        assert!(f.ui_rx.try_recv().is_err(), "captured Cancel clears hover without a second message");
        assert_eq!(f.pen(2, PenPhase::Hover, [500.0, 500.0], 230), (true, vec![]));
        assert_eq!(
            f.pen(2, PenPhase::Hover, [50.0, 50.0], 235),
            (false, vec![RouterAction::ContentPointerHover(None)])
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: Some([50.0, 50.0]),
                source: Some(PointerSource::Pen { tool_id: 2 }),
                ..
            }
        ));
    }

    #[test]
    fn pointer_withdrawal_cancels_the_captured_owner_and_only_an_active_pinch() {
        let mut f = RouterFixture::new();
        let button = |pressed| RouterInput::PointerButton {
            button: MouseButton::Primary, pressed, scale: 2.0, modifiers: KeyModifiers::default(),
            press_grant: None, time: InputTimestamp::same(10),
        };
        let withdrawn = || RouterInput::PointerCancel { scale: 2.0, time: InputTimestamp::same(20) };
        let enter = |x| pointer_enter([x, 75.0]);
        f.send(enter(350.0));
        f.send(button(true));
        f.send(RouterInput::Pinch {
            phase: GesturePhase::Begin, origin_logical: None, delta_logical: [0.0; 2],
            scale_factor: 2.0, gesture_scale: Some(1.5), rotation_radians: 0.0, time_ns: 15, explicit_end: true,
        });
        assert!(matches!(f.send(withdrawn()).as_slice(), [
            RouterAction::ContentPointer { phase: PointerPhase::Cancel, position_physical: [700.0, 150.0], .. },
            RouterAction::ContentPinch { phase: GesturePhase::Cancel, scale: 1.5, time_ns: 20, explicit_end: true, .. },
        ]));
        assert!(f.send(withdrawn()).is_empty());
        f.send(enter(25.0));
        f.send(button(true));
        f.send(withdrawn());
        assert!(f.ui_rx.try_iter().any(|event| matches!(event,
            ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. }
        )));
        assert!(!f.router.has_pointer_capture());
        f.send(enter(350.0));
        assert!(matches!(f.send(button(true)).as_slice(), [
            RouterAction::ContentPointer { phase: PointerPhase::Down, .. },
        ]));
    }

    #[test]
    fn captured_ui_drag_delivers_one_terminal_and_allocates_nothing_on_steady_motion() {
        let mut f = RouterFixture::new();
        let motion = |x, t| RouterInput::PointerMove { buttons: None, position_logical: [x, 200.0], scale: 1.0,
            modifiers: KeyModifiers::default(), time: InputTimestamp::same(t) };
        let button = |pressed, t| RouterInput::PointerButton { button: MouseButton::Primary, pressed, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(t) };
        f.send(motion(100.0, 10));
        f.send(button(true, 20));
        f.send(motion(110.0, 25));
        let _ = f.ui_rx.try_iter().count();
        let (_, allocations) = super::allocations::count_heap_allocs(|| {
            f.router.handle(motion(500.0, 30), |_| panic!("captured UI contact escaped to canvas"));
        });
        assert_eq!(allocations, 0);
        f.send(button(false, 40));
        for expected in [PointerPhase::Move, PointerPhase::Up] {
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase, .. }) if phase == expected));
        }
        assert!(f.ui_rx.try_recv().is_err() && f.comp_rx.try_recv().is_err());
    }

    #[test]
    fn direct_axis_scroll_emits_an_ordered_scroll_node_update_and_one_ui_event() {
        let mut f = RouterFixture::new();
        let scroll = crate::state::push_test_scroll(&mut ctk_scene::ScrollTree::new(), TransformId::ROOT);
        let regions = Arc::clone(&f.shared.ui.presented_hits().regions);
        f.shared.ui.publish_presented_hits_arc(8, regions);
        f.shared.ui.direct_scrolls.lock().unwrap().update(
            8,
            vec![DirectScrollTarget {
                key: ScrollAreaKey(4),
                scroll_id: scroll,
                viewport_rect: Rect::new(0.0, 0.0, 300.0, 900.0),
                offset_y: 10.0,
                max_scroll_y: 200.0, axis: ctk::GestureAxis::Vertical,
            }],
        );
        f.send(RouterInput::Scroll {
            position_logical: Some([120.0, 200.0]),
            scale: 1.0,
            motion: ScrollMotion::pixels(ScrollSource::Touchpad, [0.0, 25.0]),
            modifiers: KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            time_ns: 50,
        });
        assert!(matches!(
            f.comp_rx.try_recv().unwrap(),
            CompMsg::CancelScrollFling(ScrollAreaKey(4))
        ));
        let seq2 = match f.comp_rx.try_recv().unwrap() {
            CompMsg::ScrollTo {
                scene_seq,
                id,
                offset_y,
                input_ns,
                input_seq,
            } => {
                assert_eq!((scene_seq, id, offset_y, input_ns), (8, scroll, 35.0, 50));
                input_seq
            }
            _ => panic!("expected scroll node update"),
        };
        assert!(seq2 > 0);
        let ui_seq2 = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Scroll {
                input_seq,
                modifiers,
                ..
            } => {
                assert!(modifiers.ctrl);
                input_seq
            }
            _ => panic!("expected ShellUiMsg::Scroll"),
        };
        assert_eq!(seq2, ui_seq2);
        assert!(f.comp_rx.try_recv().is_err() && f.ui_rx.try_recv().is_err());

        f.send(RouterInput::Scroll {
            position_logical: Some([120.0, 200.0]), scale: 1.0,
            motion: ScrollMotion::wheel([0, 120]), modifiers: KeyModifiers::default(), time_ns: 60,
        });
        let _ = f.comp_rx.try_recv();
        let detent = match f.comp_rx.try_recv().unwrap() {
            CompMsg::ScrollTo { offset_y, .. } => offset_y - 35.0,
            _ => panic!("expected scroll node update"),
        };
        assert!((detent - 900f32.powf(2.0 / 3.0)).abs() < 1e-3, "a wheel detent scrolls page^(2/3) like GTK, got {detent}");
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Scroll { delta_logical, .. } if (delta_logical[1] - detent).abs() < 1e-3));
    }

    #[test]
    fn scroll_streams_reach_the_ui_as_notches_touchpad_gestures_and_lifts() {
        let mut f = RouterFixture::new();
        let scroll = crate::state::push_test_scroll(&mut ctk_scene::ScrollTree::new(), TransformId::ROOT);
        let regions = Arc::clone(&f.shared.ui.presented_hits().regions);
        f.shared.ui.publish_presented_hits_arc(8, regions);
        f.shared.ui.direct_scrolls.lock().unwrap().update(8, vec![DirectScrollTarget {
            key: ScrollAreaKey(4), scroll_id: scroll, viewport_rect: Rect::new(0.0, 0.0, 300.0, 900.0),
            offset_y: 10.0, max_scroll_y: 200.0, axis: ctk::GestureAxis::Vertical,
        }]);
        let web = |dy| ScrollMotion::pixels(ScrollSource::Unknown, [0.0, dy]);
        let lift = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 0.0]), phase: ScrollPhase::End, host_momentum: false };
        let ms = 1_000_000;
        let stream = [
            (web(3.0), 0), (web(5.5), 8), (lift, 16),
            (web(100.0), 200), (web(4.0), 210),
            (web(4.0), 400),
            (ScrollMotion::wheel([0, 120]), 600),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 2.0]), phase: ScrollPhase::Update, host_momentum: false }, 610),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 1.5]), phase: ScrollPhase::Momentum, host_momentum: false }, 626),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 0.0]), phase: ScrollPhase::MomentumEnd, host_momentum: false }, 642),
        ];
        let mut gestures = Vec::new();
        for (motion, at) in stream {
            f.send(RouterInput::Scroll { position_logical: Some([120.0, 200.0]), scale: 1.0, motion, modifiers: KeyModifiers::default(), time_ns: at * ms });
            gestures.extend(f.ui_rx.try_iter().filter_map(|msg| match msg { ShellUiMsg::Scroll { gesture, .. } => Some(gesture), _ => None }));
        }
        use ctk::{GlideSource::App, ScrollGesture::{Detent, End, Held, Lift, Momentum, Stream}};
        assert_eq!(gestures, [Stream(App), Stream(App), Lift(App), Detent, Detent, Stream(App), Detent, Held, Momentum, End],
            "small browser deltas are a touchpad, a large first delta is a notch for its whole stream, known platform momentum stays momentum until it ends, and a lift with no motion still reaches the UI");

        f.shared.ui.direct_scrolls.lock().unwrap().update(9, vec![DirectScrollTarget {
            key: ScrollAreaKey(4), scroll_id: scroll, viewport_rect: Rect::new(0.0, 0.0, 300.0, 900.0),
            offset_y: 190.0, max_scroll_y: 200.0, axis: ctk::GestureAxis::Vertical,
        }]);
        let regions = Arc::clone(&f.shared.ui.presented_hits().regions);
        f.shared.ui.publish_presented_hits_arc(9, regions);
        let _ = f.comp_rx.try_iter().count();
        f.send(RouterInput::Scroll { position_logical: Some([120.0, 200.0]), scale: 1.0,
            motion: ScrollMotion::pixels(ScrollSource::Touchpad, [0.0, 25.0]), modifiers: KeyModifiers::default(), time_ns: 700 * ms });
        assert!(f.comp_rx.try_recv().is_err(), "a touchpad scroll past the end is left to the scroll view's rubber band");
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Scroll { gesture: Stream(App), .. })));
    }

    #[test]
    fn canvas_scroll_latches_through_momentum_and_stops_before_ui_interrupts() {
        let mut f = RouterFixture::new();
        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        regions.push(Rect::new(0.0, 0.0, 200.0, 400.0), true, None);
        f.shared.ui.publish_presented_hits(1, regions.build());
        let ms = 1_000_000;
        let mods = KeyModifiers::default();

        let update = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([4.0, 6.0]), phase: ScrollPhase::Update, host_momentum: true };
        let end = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 0.0]), phase: ScrollPhase::End, host_momentum: true };
        let mom = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([3.0, 4.0]), phase: ScrollPhase::Momentum, host_momentum: true };
        let mom_end = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0.0, 0.0]), phase: ScrollPhase::MomentumEnd, host_momentum: true };

        assert!(matches!(f.send(RouterInput::Scroll { position_logical: Some([500.0, 200.0]), scale: 1.0, motion: update, modifiers: mods, time_ns: 10 * ms }).as_slice(), [RouterAction::ContentScroll(_)]));
        assert!(matches!(f.send(RouterInput::Scroll { position_logical: Some([50.0, 200.0]), scale: 1.0, motion: end, modifiers: mods, time_ns: 18 * ms }).as_slice(), [RouterAction::ContentScroll(_)]));
        assert!(matches!(f.send(RouterInput::Scroll { position_logical: Some([50.0, 200.0]), scale: 1.0, motion: mom, modifiers: mods, time_ns: 26 * ms }).as_slice(), [RouterAction::ContentScroll(_)]));
        assert!(matches!(f.send(RouterInput::Scroll { position_logical: Some([50.0, 200.0]), scale: 1.0, motion: mom_end, modifiers: mods, time_ns: 34 * ms }).as_slice(), [RouterAction::ContentScroll(_)]));

        let local_stream = ScrollMotion::pixels(ScrollSource::Unknown, [4.0, 6.0]);
        for (idx, interrupt) in [
            RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(110 * ms) },
            RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([50.0, 200.0]), press_grant: None, time: InputTimestamp::same(110 * ms) }] },
            RouterInput::Key { key: ctk::KeyEvent::Press { key: ctk::KeyPress { keysym: 0x61, utf8: "a".into(), modifiers: mods }, phase: ctk::KeyPhase::Down(None) }, time_ns: 110 * ms },
            RouterInput::Scroll { position_logical: Some([50.0, 200.0]), scale: 1.0, motion: ScrollMotion::wheel([0, 120]), modifiers: mods, time_ns: 200 * ms },
            RouterInput::Pinch { phase: GesturePhase::Begin, origin_logical: Some([50.0, 200.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: 110 * ms, explicit_end: false },
            RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(110 * ms) },
        ].into_iter().enumerate() {
            f.send(pointer_enter([50.0, 200.0]));
            let t0 = (idx as u64 + 1) * 500 * ms;
            assert!(matches!(f.send(RouterInput::Scroll { position_logical: Some([500.0, 200.0]), scale: 1.0, motion: local_stream, modifiers: mods, time_ns: t0 }).as_slice(), [RouterAction::ContentScroll(_)]));
            let out = f.send(interrupt);
            assert!(out.iter().any(|a| matches!(a, RouterAction::ContentStopScroll)), "interrupt {idx} must signal ContentStopScroll: {out:?}");
            f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t0 + 20 * ms) });
            f.send(RouterInput::TouchCancelAll { scale: 1.0, time: InputTimestamp::same(t0 + 20 * ms) });
            f.send(RouterInput::Pinch { phase: GesturePhase::End, origin_logical: Some([50.0, 200.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: t0 + 20 * ms, explicit_end: false });
        }
    }

    #[test]
    fn retiring_a_menu_during_button_down_preserves_the_next_click() {
        for (next, late_up) in [(None, false), (None, true), (Some(22), false)] {
            let mut f = RouterFixture::new();
            let rect = Rect::new(200.0, 40.0, 120.0, 100.0);
            let enter = || pointer_enter([250.0, 80.0]);
            let button = |pressed, ns| RouterInput::PointerButton {
                button: MouseButton::Primary, pressed, scale: 1.0, modifiers: KeyModifiers::default(),
                press_grant: None, time: InputTimestamp::same(ns),
            };
            f.publish_menu(21, rect, 1);
            f.send(enter());
            f.send(button(true, 1));
            assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::MenuPointerClick { generation: 21, rows_id: 1, .. })));
            f.router.set_popup_generation(PopupSlot::Tooltip, None);
            assert!(f.router.has_pointer_capture());

            match next {
                Some(generation) => f.publish_menu(generation, rect, 2),
                None => f.clear_menu(),
            }
            if late_up {
                f.send(button(false, 2));
                assert!(!f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, .. })));
            }
            f.send(button(true, 3));
            if let Some(generation) = next {
                assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::MenuPointerClick { generation: g, rows_id: 2, .. } if g == generation)));
            } else {
                assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })));
                assert!(f.router.pointer_captured_by_ui());
            }
            f.send(button(false, 4));
            assert!(!f.router.has_pointer_capture());
        }
    }

    #[test]
    fn outside_press_on_a_declared_popup_trigger_reaches_the_ui_instead_of_dismissing() {
        let mut f = RouterFixture::new();
        let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        b.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
        let trig = b.push(Rect::new(10.0, 0.0, 40.0, 30.0), true, None);
        b.set_menu_trigger(trig, true);
        let mut regions = b.build().with_surfaces(
            Arc::from([test_menu_surface(7, None)]),
            8.0,
        );
        regions.4 = Some(ctk_scene::PresentedMenu {
            generation: 7,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 1,
                outline: ctk_scene::PopupOutline::rectangular(Rect::new(10.0, 32.0, 120.0, 80.0)),
                rows: Arc::from([]),
            }]),
        });
        f.shared.ui.set_hit_regions(regions);
        let mods = KeyModifiers::default();
        let button = |pressed, ns| RouterInput::PointerButton {
            button: MouseButton::Primary, pressed, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(ns),
        };
        f.send(pointer_enter([20.0, 10.0]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([20.0, 10.0]), .. }));
        assert!(f.send(button(true, 10)).is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Down, position_logical: [20.0, 10.0], .. }));
        f.send(button(false, 11));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Up, .. }));
        assert_eq!(f.pen(5, PenPhase::Down, [30.0, 20.0], 12), (false, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 5 }, .. }));
        let _ = f.pen(5, PenPhase::Up, [30.0, 20.0], 13);
        while f.ui_rx.try_recv().is_ok() {}
        let finger = |phase, ns| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput {
            slot: 2, phase, position_logical: Some([25.0, 15.0]), press_grant: None, time: InputTimestamp::same(ns) }] };
        let after_pen = 13;
        assert!(f.send(finger(PointerPhase::Down, after_pen)).is_empty(), "a finger on a declared trigger does not dismiss the menu");
        assert!(std::iter::from_fn(|| f.ui_rx.try_recv().ok()).any(|msg| matches!(msg, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { .. }, .. })),
            "the finger's press reaches the UI, which switches to its menu");
        let _ = f.send(finger(PointerPhase::Up, after_pen + 1));
        while f.ui_rx.try_recv().is_ok() {}
        f.send(pointer_enter([100.0, 200.0]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([100.0, 200.0]), .. }));
        assert!(f.send(button(true, 14)).is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::menu(7)]));
    }

    #[test]
    fn popup_routes_pen_and_mouse_with_generation_and_outside_press_owns_sequence() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();

        f.router.set_popup_generation(PopupSlot::Tooltip, Some(10));
        let actions = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: [500.0, 300.0],
            scale: 1.0,
            modifiers: mods,
            time: InputTimestamp::same(10),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointerHover(Some(([500.0, 300.0], 10)))]
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: Some([500.0, 300.0]),
                source: Some(PointerSource::Mouse { .. }),
                input_ns: 10,
                ..
            }
        ));

        let esc = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        };
        let actions = f.send(RouterInput::Key {
            key: esc.clone().into(),
            time_ns: 20,
        });
        assert!(actions.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Key {
                key,
                input_ns: 20,
            } if key == esc.clone().into()
        ));
        let release = ctk::KeyEvent::End(ctk::KeyEnd::Released(esc.keysym));
        assert!(f.send(RouterInput::Key { key: release.clone(), time_ns: 21 }).is_empty());
        assert!(matches!(crate::state::UiMsg::<(), ()>::from(f.ui_rx.try_recv().unwrap()), crate::state::UiMsg::Key { key, input_ns: 21 } if key == release));
        assert!(f.ui_rx.try_recv().is_err());

        f.publish_menu(21, Rect::new(20.0, 10.0, 140.0, 100.0), 5);
        f.send(pointer_enter([40.0, 20.0]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuPointerMotion {
                generation: 21,
                position_logical: [40.0, 20.0]
            }
        ));
        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: true,
                scale: 1.0,
                modifiers: mods,
                press_grant: None,
                time: InputTimestamp::same(35),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuPointerClick {
                generation: 21,
                rows_id: 5,
                row: None,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [40.0, 20.0],
                input_ns: 35
            }
        ));
        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: false,
                scale: 1.0,
                modifiers: mods,
                press_grant: None,
                time: InputTimestamp::same(36),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuPointerMotion { generation: 21, position_logical: [40.0, 20.0] }
        ));
        assert!(f.ui_rx.try_recv().is_err());

        let mut pen_actions = Vec::new();
        let (to_content, routed) = f.pen_with(77, PenPhase::Hover, [32.0, 64.0], mods, None, 40);
        pen_actions.extend(routed);
        assert!(!to_content);
        assert!(pen_actions.is_empty(), "popup hover was already withdrawn");
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuPointerMotion {
                generation: 21,
                position_logical: [32.0, 64.0]
            }
        ));
        pen_actions.clear();
        let (to_content, routed) = f.pen_with(77, PenPhase::Down, [32.0, 64.0], mods, None, 41);
        pen_actions.extend(routed);
        assert!(!to_content && pen_actions.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuGesture {
                generation: 21,
                rows_id: 5,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 77 },
                    phase: PointerPhase::Down,
                    row: None,
                    pos: [32.0, 64.0],
                    ..
                },
                input_ns: 41,
            }
        ));
        let (to_content, _) = f.pen_with(77, PenPhase::Up, [32.0, 64.0], mods, None, 42);
        assert!(!to_content);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuGesture {
                generation: 21,
                rows_id: 5,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 77 },
                    phase: PointerPhase::Up,
                    row: None,
                    pos: [32.0, 64.0],
                    ..
                },
                input_ns: 42,
            }
        ));
        assert!(f.ui_rx.try_recv().is_err());

        f.send(pointer_enter([450.0, 80.0]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([450.0, 80.0]), .. }));
        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::same(50),
        });
        assert_eq!(actions, [RouterAction::ContentPointerHover(None)], "the dismissing press only withdraws the canvas hover");
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::menu(21)]
        ));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(
            f.send(RouterInput::PointerMove {
                buttons: None,
                position_logical: [460.0, 85.0],
                scale: 1.0,
                modifiers: mods,
                time: InputTimestamp::same(51),
            })
            .is_empty()
        );
        assert_eq!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: false,
                scale: 1.0,
                modifiers: mods,
                press_grant: None,
                time: InputTimestamp::same(52),
            }),
            [RouterAction::ContentPointerHover(Some(([460.0, 85.0], 52)))],
            "releasing a press that only dismissed the menu gives the canvas its hover and cursor back"
        );
        assert!(f.ui_rx.try_iter().all(|msg| matches!(msg, ShellUiMsg::PointerHover { position_logical: Some([460.0, 85.0]), .. })),
            "and the chrome learns where the pointer is");

        f.publish_menu(22, Rect::new(20.0, 10.0, 140.0, 100.0), 6);
        let (to_content, pen_out) = f.pen(88, PenPhase::Down, [450.0, 80.0], 60);
        assert!(!to_content);
        assert_eq!(pen_out, vec![RouterAction::ContentPointerHover(None)]);
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(88, PenPhase::Move, [460.0, 90.0], 61), (false, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(88, PenPhase::Up, [460.0, 90.0], 62), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::menu(22)]
        ));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(88, PenPhase::Down, [460.0, 90.0], 63), (true, vec![]),
            "the very next pen stroke reaches the canvas before the closed frame presents");
        assert_eq!(f.pen(88, PenPhase::Up, [465.0, 92.0], 64), (true, vec![]));
    }

    #[test]
    fn a_pen_batch_reaches_content_whole_and_predictions_follow_only_content_contacts() {
        let mut f = RouterFixture::new();
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 2., modifiers: KeyModifiers::default(), press_grant: None });
        let mut pen7 = ContactNormalizer::new();
        let mut pen9 = ContactNormalizer::new();
        let real = test_batch_with(&mut pen7, 7, content_input::PressButton::Primary, BatchKind::Real, &[
            test_sample(PenPhase::Down, [1200.0, 800.0], 1),
            test_sample(PenPhase::Move, [1210.0, 800.0], 2),
            test_sample(PenPhase::Move, [1220.0, 800.0], 3),
        ]);
        let actions = f.send(contact(real.clone()));
        assert!(matches!(actions.as_slice(), [RouterAction::ContentContact { batch, route: ContactRoute::Direct, .. }] if *batch == real));
        let predicted = test_batch_with(&mut pen7, 7, content_input::PressButton::Primary, BatchKind::Predicted, &[test_sample(PenPhase::Move, [1230.0, 800.0], 4)]);
        assert_eq!(f.send(contact(predicted)).len(), 1);
        assert!(f.ui_rx.try_recv().is_err());

        let chrome = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [240.0, 160.0], 5), test_sample(PenPhase::Move, [250.0, 160.0], 6)]);
        assert!(f.send(contact(chrome)).is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Down, position_logical: [120.0, 80.0], .. }));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::Pointer { phase: PointerPhase::Move, position_logical: [125.0, 80.0], .. }));
        let ignored = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Predicted, &[test_sample(PenPhase::Move, [260.0, 160.0], 7)]);
        assert!(f.send(contact(ignored)).is_empty());
    }

    #[test]
    fn a_pen_over_a_pen_surface_reaches_the_ui_and_hands_its_real_samples_to_content() {
        let mut f = RouterFixture::new();
        let mut regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        regions.3 = Arc::from([Rect::new(100.0, 50.0, 100.0, 100.0)]);
        f.shared.ui.set_hit_regions(regions);
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 2., modifiers: KeyModifiers::default(), press_grant: None });
        let mut pen9 = ContactNormalizer::new();
        let mut pen11 = ContactNormalizer::new();
        let hover = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [240.0, 160.0], 1)]);
        assert!(matches!(f.send(contact(hover.clone())).as_slice(), [RouterAction::PenSurfaceContact { batch }] if *batch == hover));
        let press = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [240.0, 160.0], 2), test_sample(PenPhase::Move, [250.0, 170.0], 3)]);
        assert!(matches!(f.send(contact(press.clone())).as_slice(), [RouterAction::PenSurfaceContact { batch }] if *batch == press));
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, position_logical: [120.0, 80.0], .. })));
        let predicted = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Predicted, &[test_sample(PenPhase::Move, [260.0, 170.0], 4)]);
        assert!(f.send(contact(predicted)).is_empty());
        let outside = test_batch_with(&mut pen9, 9, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [500.0, 170.0], 5)]);
        assert!(f.send(contact(outside)).is_empty(), "the panel keeps the drag but samples outside its surface stay private");
        let chrome = test_batch_with(&mut pen11, 11, content_input::PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [100.0, 600.0], 6)]);
        assert!(f.send(contact(chrome)).is_empty());
    }

    #[test]
    fn pen_side_buttons_pressed_before_or_during_a_canvas_stroke_keep_it_one_content_contact() {
        use content_input::PressButton;
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: KeyModifiers::default(), press_grant: None });
        for button in [PressButton::Middle, PressButton::Secondary, PressButton::Other] {
            for held_before in [false, true] {
                let mut f = RouterFixture::new();
                let mut pen7 = ContactNormalizer::new();
                let stroke = [(PenPhase::Down, [600.0, 400.0]), (PenPhase::Move, [650.0, 420.0]), (PenPhase::Move, [700.0, 400.0]), (PenPhase::Up, [700.0, 400.0])];
                for (index, (phase, position)) in stroke.into_iter().enumerate() {
                    let active_button = if held_before || index == 2 { button } else { PressButton::Primary };
                    let batch = test_batch_with(&mut pen7, 7, active_button, BatchKind::Real, &[test_sample(phase, position, 1 + index as u64)]);
                    let actions = f.send(contact(batch.clone()));
                    assert!(matches!(actions.as_slice(), [RouterAction::ContentContact { batch: routed, route: ContactRoute::Direct, .. }] if *routed == batch),
                        "{button:?} held_before={held_before} {phase:?}: {actions:?}");
                }
                assert!(f.ui_rx.try_recv().is_err(), "side buttons never reach the UI during a canvas stroke");
                assert!(f.comp_rx.try_recv().is_err(), "side buttons never move the canvas");
            }
        }
    }

    #[test]
    fn pen_button_changes_during_ui_canvas_and_canceled_contacts_deliver_once() {
        use content_input::PressButton;
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: KeyModifiers::default(), press_grant: None });
        let take_pen_buttons = |f: &mut RouterFixture| -> Vec<(PressButton, bool)> {
            f.ui_rx.try_iter().filter_map(|msg| match msg {
                ShellUiMsg::PenButton { button, canceled, .. } => Some((button, canceled)),
                _ => None,
            }).collect()
        };

        let mut f = RouterFixture::new();
        let mut pen = ContactNormalizer::new();
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Hover, [120.0, 80.0], 1)])));
        assert_eq!(take_pen_buttons(&mut f), vec![(PressButton::Secondary, false)]);
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [120.0, 80.0], 2)])));
        assert!(take_pen_buttons(&mut f).is_empty());
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Predicted, &[test_sample(PenPhase::Move, [122.0, 80.0], 3)])));
        assert!(take_pen_buttons(&mut f).is_empty(), "predicted samples never report button changes");
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [124.0, 80.0], 4)])));
        assert_eq!(take_pen_buttons(&mut f), vec![(PressButton::Primary, false)]);
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Move, [128.0, 80.0], 5)])));
        assert_eq!(take_pen_buttons(&mut f), vec![(PressButton::Secondary, false)]);
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [128.0, 80.0], 6)])));
        assert_eq!(take_pen_buttons(&mut f), vec![(PressButton::Primary, false)]);
        let _ = f.send(contact(test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [128.0, 80.0], 7)])));
        assert!(take_pen_buttons(&mut f).is_empty());

        let mut fc = RouterFixture::new();
        let mut penc = ContactNormalizer::new();
        let _ = fc.send(contact(test_batch_with(&mut penc, 8, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Hover, [600.0, 400.0], 1)])));
        assert_eq!(take_pen_buttons(&mut fc), vec![(PressButton::Secondary, false)]);
        let down = test_batch_with(&mut penc, 8, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [600.0, 400.0], 2)]);
        assert!(matches!(fc.send(contact(down)).as_slice(), [RouterAction::ContentContact { .. }]));
        assert!(take_pen_buttons(&mut fc).is_empty());
        let rel = test_batch_with(&mut penc, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [640.0, 410.0], 3)]);
        assert!(matches!(fc.send(contact(rel)).as_slice(), [RouterAction::ContentContact { .. }]));
        assert!(take_pen_buttons(&mut fc).is_empty());
        let up = test_batch_with(&mut penc, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [640.0, 410.0], 4)]);
        assert!(matches!(fc.send(contact(up)).first(), Some(RouterAction::ContentContact { .. })));
        assert!(take_pen_buttons(&mut fc).is_empty());
        let _ = fc.send(contact(test_batch_with(&mut penc, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [640.0, 410.0], 5)])));
        assert_eq!(take_pen_buttons(&mut fc), vec![(PressButton::Primary, false)], "post-stroke hover reports release so app hold state clears");
        let _ = fc.send(contact(test_batch_with(&mut penc, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [640.0, 410.0], 6)])));
        assert!(take_pen_buttons(&mut fc).is_empty());

        let mut fx = RouterFixture::new();
        let mut penx = ContactNormalizer::new();
        let _ = fx.send(contact(test_batch_with(&mut penx, 9, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Hover, [120.0, 80.0], 1)])));
        assert_eq!(take_pen_buttons(&mut fx), vec![(PressButton::Secondary, false)]);
        let _ = fx.send(contact(test_batch_with(&mut penx, 9, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [120.0, 80.0], 2)])));
        assert!(take_pen_buttons(&mut fx).is_empty());
        let _ = fx.send(contact(test_batch_with(&mut penx, 9, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Cancel, [120.0, 80.0], 3)])));
        assert_eq!(take_pen_buttons(&mut fx), vec![(PressButton::Primary, true)]);
        let _ = fx.send(contact(test_batch_with(&mut penx, 9, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [120.0, 80.0], 4)])));
        assert!(take_pen_buttons(&mut fx).is_empty());

        let mut fb = RouterFixture::new();
        let mut penb = ContactNormalizer::new();
        let _ = fb.send(contact(test_batch_with(&mut penb, 10, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Hover, [120.0, 80.0], 1)])));
        assert_eq!(take_pen_buttons(&mut fb), vec![(PressButton::Secondary, false)]);
        let _ = fb.send(contact(test_batch_with(&mut penb, 10, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [120.0, 80.0], 2)])));
        assert!(take_pen_buttons(&mut fb).is_empty());
        let _ = fb.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(3) });
        assert_eq!(take_pen_buttons(&mut fb), vec![(PressButton::Primary, true)]);
        let _ = fb.send(contact(test_batch_with(&mut penb, 10, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Move, [122.0, 80.0], 4)])));
        let _ = fb.send(contact(test_batch_with(&mut penb, 10, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Cancel, [122.0, 80.0], 5)])));
        assert!(take_pen_buttons(&mut fb).is_empty(), "suppressed post-blur contact never re-presses the side button");
    }

    #[test]
    fn pen_stroke_over_canvas_emits_zero_ui_messages_even_across_chrome() {
        let mut f = RouterFixture::new();
        let (down_to_content, down_actions) = f.pen(7, PenPhase::Down, [600.0, 400.0], 1);
        assert!(down_to_content && down_actions.is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.comp_rx.try_recv().is_err());

        for i in 0..500u64 {
            let x = if i % 2 == 0 { 600.0 + (i % 100) as f32 } else { 100.0 };
            let (move_to_content, move_actions) =
                f.pen(7, PenPhase::Move, [x, 400.0], 10 + i);
            assert!(move_to_content && move_actions.is_empty());
        }
        let (up_to_content, up_actions) = f.pen(7, PenPhase::Up, [100.0, 400.0], 1000);
        assert!(up_to_content && up_actions.is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover {
            position_logical: Some([100.0, 400.0]), source: Some(PointerSource::Pen { tool_id: 7 }), input_ns: 1000, ..
        }), "only the release over chrome reaches the UI");
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.comp_rx.try_recv().is_err());
    }

    #[test]
    fn pen_on_chrome_preserves_tool_id_modifiers_and_serial() {
        let mut f = RouterFixture::new();
        let shift = KeyModifiers {
            shift: true,
            ..Default::default()
        };
        let (to_content, mut actions) = f.pen_with(99, PenPhase::Down, [120.0, 80.0], shift, Some(test_grant(777)), 10);
        assert!(!to_content && actions.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Pen { tool_id: 99 },
                position_logical: [120.0, 80.0],
                modifiers,
                press_grant: Some(ref g),
                input_ns: 10,
                ..
            } if modifiers == shift && g.serial() == Some(777)
        ));

        let (to_content, routed) = f.pen_with(99, PenPhase::Move, [420.0, 80.0], shift, None, 20);
        actions.extend(routed);
        assert!(!to_content && actions.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                source: PointerSource::Pen { tool_id: 99 },
                position_logical: [420.0, 80.0],
                modifiers,
                press_grant: None,
                input_ns: 20,
                ..
            } if modifiers == shift
        ));

        let (_, cancelled_pens) = f.router.cancel_ui_captures(30);
        assert_eq!(cancelled_pens, vec![99]);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Cancel,
                source: PointerSource::Pen { tool_id: 99 },
                position_logical: [420.0, 80.0],
                ..
            }
        ));
    }

    #[test]
    fn circular_hit_region_corner_routes_to_content_and_center_routes_to_ui() {
        let mut f = RouterFixture::new();
        let mut builder = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        builder.push_shaped(
            Rect::new(400.0, 400.0, 60.0, 60.0),
            ShapeKind::Circle,
            Radii::ZERO,
            true,
            None,
        );
        f.shared.ui.set_hit_regions(builder.build());

        let corner = [403.0, 403.0];
        let center = [430.0, 430.0];
        let mods = KeyModifiers::default();

        assert!(!f.router.hits_ui(corner, ctk_scene::HitPointerKind::Mouse));
        assert!(f.router.hits_ui(center, ctk_scene::HitPointerKind::Mouse));

        f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: corner,
            scale: 1.0,
            modifiers: mods,
            time: InputTimestamp::same(10),
        });
        let corner_down = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: mods,
            press_grant: Some(test_grant(1)),
            time: InputTimestamp::same(20),
        });
        assert!(matches!(
            corner_down.as_slice(),
            [RouterAction::ContentPointer {
                phase: PointerPhase::Down,
                position_physical: [403.0, 403.0],
                ..
            }]
        ));
        assert!(f.ui_rx.try_recv().is_err());

        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 1.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::same(25),
        });

        f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: center,
            scale: 1.0,
            modifiers: mods,
            time: InputTimestamp::same(30),
        });
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: Some([430.0, 430.0]),
                ..
            }
        ));
        let center_down = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: mods,
            press_grant: Some(test_grant(2)),
            time: InputTimestamp::same(40),
        });
        assert!(center_down.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                position_logical: [430.0, 430.0],
                ..
            }
        ));

        assert_eq!(f.pen(5, PenPhase::Down, corner, 50), (true, vec![]));
        assert_eq!(f.pen(5, PenPhase::Up, corner, 55), (true, vec![]));
        assert_eq!(f.pen(5, PenPhase::Down, center, 60), (false, vec![RouterAction::ContentPointerHover(None)]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Pen { tool_id: 5 },
                position_logical: [430.0, 430.0],
                ..
            }
        ));
    }

    #[test]
    fn mouse_chord_keeps_initiating_capture_and_pen_removal_cancels_ui() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();

        let _ = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: [50.0, 50.0],
            scale: 1.0,
            modifiers: mods,
            time: InputTimestamp::same(10),
        });
        let _ = f.ui_rx.try_recv();

        let a1 = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: mods,
            press_grant: Some(test_grant(1)),
            time: InputTimestamp::same(20),
        });
        assert!(a1.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                ..
            }
        ));

        let _ = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: [500.0, 50.0],
            scale: 1.0,
            modifiers: mods,
            time: InputTimestamp::same(25),
        });
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                ..
            }
        ));

        let mid_down = f.send(RouterInput::PointerButton {
            button: MouseButton::Middle,
            pressed: true,
            scale: 1.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::same(30),
        });
        assert!(mid_down.is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        let mid_up = f.send(RouterInput::PointerButton {
            button: MouseButton::Middle,
            pressed: false,
            scale: 1.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::same(40),
        });
        assert!(mid_up.is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.router.has_pointer_capture());

        assert!(!f.router.try_secondary_click(
            PointerSource::Mouse { button: MouseButton::Secondary },
            Some([50.0, 50.0]),
            mods,
            45,
            |_| {},
        ));

        let pri_up = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 1.0,
            modifiers: mods,
            press_grant: None,
            time: InputTimestamp::same(50),
        });
        assert!(pri_up.is_empty());
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Up,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                ..
            }
        ));
        assert!(!f.router.has_pointer_capture());

        assert_eq!(f.pen(9, PenPhase::Down, [40.0, 40.0], 60), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Pen { tool_id: 9 },
                ..
            }
        ));
        f.router.pen_leave(9, 70, false, |_| panic!("chrome pen never claimed the canvas"));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Cancel,
                source: PointerSource::Pen { tool_id: 9 },
                position_logical: [40.0, 40.0],
                ..
            }
        ));
        assert!(f.ui_rx.try_recv().is_err());
    }

    #[test]
    fn canvas_latched_pen_crossing_ui_panel_sends_only_its_release_hover() {
        let mut f = RouterFixture::new();
        assert_eq!(f.pen(5, PenPhase::Down, [450.0, 200.0], 10), (true, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        for i in 0..20 {
            let pt = [40.0 + i as f32 * 2.0, 40.0 + i as f32];
            assert_eq!(f.pen(5, PenPhase::Move, pt, 20 + i as u64), (true, vec![]));
            assert!(f.ui_rx.try_recv().is_err());
        }
        assert_eq!(f.pen(5, PenPhase::Up, [80.0, 60.0], 100), (true, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { source: Some(PointerSource::Pen { tool_id: 5 }), .. }));
        assert!(f.ui_rx.try_recv().is_err());
    }

    #[test]
    fn pen_hover_and_tap_route_to_in_window_menu_without_dismissal() {
        let mut f = RouterFixture::new();
        f.publish_menu(7, Rect::new(100.0, 40.0, 180.0, 120.0), 3);

        assert_eq!(f.pen(11, PenPhase::Hover, [40.0, 20.0], 10), (false, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([40.0, 20.0]), .. }));

        assert_eq!(f.pen(11, PenPhase::Hover, [130.0, 65.0], 20), (false, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: None, .. }));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuPointerMotion { generation: 7, position_logical }
            if position_logical == [130.0, 65.0]
        ));

        assert_eq!(f.pen(11, PenPhase::Down, [130.0, 65.0], 30), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuGesture {
                generation: 7,
                rows_id: 3,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 11 },
                    phase: PointerPhase::Down,
                    pos,
                    ..
                },
                input_ns: 30,
            }
            if pos == [130.0, 65.0]
        ));
        assert_eq!(f.pen(11, PenPhase::Move, [135.0, 75.0], 40), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuGesture {
                generation: 7,
                rows_id: 3,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 11 },
                    phase: PointerPhase::Move,
                    pos,
                    ..
                },
                input_ns: 40,
            }
            if pos == [135.0, 75.0]
        ));
        assert_eq!(f.pen(11, PenPhase::Up, [135.0, 75.0], 50), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::MenuGesture {
                generation: 7,
                rows_id: 3,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 11 },
                    phase: PointerPhase::Up,
                    pos,
                    ..
                },
                input_ns: 50,
            }
            if pos == [135.0, 75.0]
        ));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.router.active_menu().is_some_and(|(m, _)| m.generation == 7));
    }

    #[test]
    fn leaving_the_active_state_ends_held_contacts_so_the_next_finger_reaches_the_ui() {
        let touch = |slot, phase, ns| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some([40.0, 40.0]), press_grant: None, time: InputTimestamp::same(ns) }],
        };
        let lifecycle = |state, ns| RouterInput::Lifecycle { state, scale: 1.0, time: InputTimestamp::same(ns) };
        let finger_down = |msgs: &[ShellUiMsg]| msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { .. }, .. }));

        let mut f = RouterFixture::new();
        f.send(touch(1, PointerPhase::Down, 10));
        let held = match f.ui_rx.try_recv() {
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, .. }) => id,
            _ => panic!("expected a UI touch down"),
        };
        f.send(lifecycle(Lifecycle::Inactive, 20));
        let ended: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(ended.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, .. } if *id == held)),
            "resigning active ends the UI touch whose lift never arrived");
        f.send(lifecycle(Lifecycle::Active, 30));
        f.send(touch(1, PointerPhase::Down, 40));
        assert!(finger_down(&f.ui_rx.try_iter().collect::<Vec<_>>()), "the next finger on the same slot reaches the UI");

        let mut f = RouterFixture::new();
        f.pen(7, PenPhase::Down, [500.0, 400.0], 10);
        f.send(lifecycle(Lifecycle::Hidden, 20));
        f.send(lifecycle(Lifecycle::Active, 30));
        let _ = f.ui_rx.try_iter().count();
        f.send(touch(2, PointerPhase::Down, 40));
        assert!(finger_down(&f.ui_rx.try_iter().collect::<Vec<_>>()), "a pen whose lift never arrived no longer rejects the finger as a palm");
    }

    #[test]
    fn palm_resting_on_canvas_or_ui_is_cancelled_by_pen_and_suppressed_until_lift() {
        let mut f = RouterFixture::new();
        let touch = |slot, phase, pos, ns| RouterInput::Touch {
            scale: 2.0,
            contacts: vec![TouchInput {
                slot,
                phase,
                position_logical: Some(pos),
                press_grant: None,
                time: InputTimestamp::same(ns),
            }],
        };

        let down_canvas = f.send(touch(1, PointerPhase::Down, [500.0, 400.0], 10));
        let palm_id = match content(&down_canvas).as_slice() {
            [ContentTouch { id, phase: PointerPhase::Down, .. }] => *id,
            other => panic!("expected canvas touch down, got {other:?}"),
        };

        let (pen_to_content, pen_down_actions) = f.pen(7, PenPhase::Down, [120.0, 20.0], 20);
        assert!(!pen_to_content);
        assert!(matches!(
            content(&pen_down_actions).as_slice(),
            [ContentTouch { id, phase: PointerPhase::Cancel, .. }] if *id == palm_id
        ));
        assert!(matches!(
            f.ui_rx.try_recv(),
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, .. })
        ));

        assert!(content(&f.send(touch(1, PointerPhase::Move, [505.0, 402.0], 25))).is_empty());
        assert_eq!(f.pen(7, PenPhase::Move, [123.0, 22.0], 28), (false, vec![]));
        assert_eq!(f.pen(7, PenPhase::Up, [124.0, 22.0], 32), (false, vec![]));
        assert!(content(&f.send(touch(1, PointerPhase::Up, [505.0, 402.0], 40))).is_empty());
        let ui_msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, source: PointerSource::Pen { tool_id: 7 }, .. })));
        assert!(!ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { source: PointerSource::Touch { .. }, .. })));

        let t2 = 50;
        assert!(f.send(touch(2, PointerPhase::Down, [40.0, 40.0], t2)).is_empty());
        let ui_palm_id = match f.ui_rx.try_recv() {
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, .. }) => id,
            _ => panic!("expected ui touch down"),
        };
        assert_eq!(f.pen(7, PenPhase::Down, [120.0, 20.0], t2 + 10), (false, vec![]));
        assert_eq!(f.pen(7, PenPhase::Up, [121.0, 20.0], t2 + 20), (false, vec![]));
        assert!(f.send(touch(2, PointerPhase::Move, [42.0, 41.0], t2 + 25)).is_empty());
        assert!(f.send(touch(2, PointerPhase::Up, [42.0, 41.0], t2 + 30)).is_empty());
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, .. } if *id == ui_palm_id)));
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, .. })));
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, source: PointerSource::Pen { tool_id: 7 }, .. })));
        assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move | PointerPhase::Up, source: PointerSource::Touch { id }, .. } if *id == ui_palm_id)));

        f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 4);
        assert_eq!(f.pen(7, PenPhase::Hover, [140.0, 70.0], t2 + 40), (false, vec![]));
        let palm_outside = f.send(touch(3, PointerPhase::Down, [180.0, 150.0], t2 + 45));
        assert!(palm_outside.is_empty());
        assert!(f.router.active_menu().is_some_and(|(m, _)| m.generation == 9));
        assert_eq!(f.pen(7, PenPhase::Down, [140.0, 70.0], t2 + 50), (false, vec![]));
        assert!(f.ui_rx.try_iter().any(|m| matches!(
            m,
            ShellUiMsg::MenuGesture {
                generation: 9,
                rows_id: 4,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 7 },
                    phase: PointerPhase::Down,
                    ..
                },
                ..
            }
        )));
        assert_eq!(f.pen(7, PenPhase::Up, [140.0, 70.0], t2 + 60), (false, vec![]));
        assert!(f.ui_rx.try_iter().any(|m| matches!(
            m,
            ShellUiMsg::MenuGesture {
                generation: 9,
                rows_id: 4,
                gesture: PopupGesture::Touch {
                    source: PointerSource::Pen { tool_id: 7 },
                    phase: PointerPhase::Up,
                    ..
                },
                ..
            }
        )));
        assert!(f.send(touch(3, PointerPhase::Up, [180.0, 150.0], t2 + 65)).is_empty());
        f.clear_menu();

        assert_eq!(f.pen(7, PenPhase::Down, [500.0, 500.0], t2 + 70), (true, vec![]));
        let palm_during_stroke = f.send(touch(4, PointerPhase::Down, [40.0, 40.0], t2 + 75));
        assert!(palm_during_stroke.is_empty());
        assert!(f.ui_rx.try_iter().next().is_none());
        assert_eq!(f.pen(7, PenPhase::Up, [540.0, 500.0], t2 + 80), (true, vec![]));
        assert!(f.send(touch(4, PointerPhase::Up, [40.0, 40.0], t2 + 85)).is_empty());

        let t3 = t2 + 90;
        let two_finger = f.send(RouterInput::Touch {
            scale: 2.0,
            contacts: vec![
                TouchInput { slot: 10, phase: PointerPhase::Down, position_logical: Some([450.0, 400.0]), press_grant: None, time: InputTimestamp::same(t3) },
                TouchInput { slot: 11, phase: PointerPhase::Down, position_logical: Some([550.0, 400.0]), press_grant: None, time: InputTimestamp::same(t3 + 1) },
            ],
        });
        assert_eq!(content(&two_finger).len(), 2);
        let two_finger_up = f.send(RouterInput::Touch {
            scale: 2.0,
            contacts: vec![
                TouchInput { slot: 10, phase: PointerPhase::Up, position_logical: Some([450.0, 400.0]), press_grant: None, time: InputTimestamp::same(t3 + 20) },
                TouchInput { slot: 11, phase: PointerPhase::Up, position_logical: Some([550.0, 400.0]), press_grant: None, time: InputTimestamp::same(t3 + 21) },
            ],
        });
        assert_eq!(content(&two_finger_up).len(), 2);

        let mut normalizer = ContactNormalizer::new();
        let down_batch = test_batch_with(
            &mut normalizer,
            7,
            content_input::PressButton::Primary,
            BatchKind::Real,
            &[
                test_sample(PenPhase::Down, [200.0, 40.0], 200),
                test_sample(PenPhase::Move, [206.0, 44.0], 204),
            ],
        );
        let pred_batch = test_batch_with(
            &mut normalizer,
            7,
            content_input::PressButton::Primary,
            BatchKind::Predicted,
            &[test_sample(PenPhase::Move, [240.0, 44.0], 208)],
        );
        let up_batch = test_batch_with(
            &mut normalizer,
            7,
            content_input::PressButton::Primary,
            BatchKind::Real,
            &[
                test_sample(PenPhase::Move, [208.0, 44.0], 210),
                test_sample(PenPhase::Up, [208.0, 44.0], 214),
            ],
        );
        f.ui_rx.try_iter().for_each(drop);
        for batch in [down_batch, pred_batch, up_batch] {
            let out = f.send(RouterInput::Contact(ContactInput {
                batch,
                scale: 2.0,
                modifiers: KeyModifiers::default(),
                press_grant: None,
            }));
            assert!(out.is_empty());
        }
        let pen_ui: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, position_logical, .. } => Some((phase, position_logical)),
            _ => None,
        }).collect();
        assert_eq!(
            pen_ui,
            vec![
                (PointerPhase::Down, [100.0, 20.0]),
                (PointerPhase::Move, [103.0, 22.0]),
                (PointerPhase::Up, [104.0, 22.0]),
            ]
        );
    }

    #[test]
    fn contact_matrix_rows_route_a_finger_by_pen_contact_and_proximity() {
        use ctk::ContactLane::{Pen, Touch};
        use PointerPhase::{Cancel, Down, Up};
        #[derive(Clone, Copy)]
        enum Step {
            Pen(PenPhase, [f32; 2]),
            PenLeave,
            Finger(i32, PointerPhase, [f32; 2]),
        }
        struct Row {
            name: &'static str,
            menu: bool,
            steps: Vec<Step>,
            ui: Vec<(ctk::ContactLane, PointerPhase)>,
            content: Vec<PointerPhase>,
            menu_after: bool,
        }
        let (chrome, canvas, in_menu, near_menu) = ([120.0, 400.0], [600.0, 400.0], [140.0, 70.0], [180.0, 150.0]);
        let stroke = |at: [f32; 2]| vec![
            Step::Pen(PenPhase::Down, at),
            Step::Pen(PenPhase::Move, [at[0] + 40.0, at[1] + 30.0]),
            Step::Pen(PenPhase::Up, [at[0] + 80.0, at[1] + 60.0]),
        ];
        let tap = |slot, at| vec![Step::Finger(slot, Down, at), Step::Finger(slot, Up, at)];
        let pen_tap = |at| vec![Step::Pen(PenPhase::Down, at), Step::Pen(PenPhase::Up, at)];
        let rows = vec![
            Row { name: "pen stroke on the canvas, then a finger tap on far chrome", menu: false,
                steps: [stroke(canvas), tap(1, chrome)].concat(),
                ui: vec![(Touch, Down), (Touch, Up)], content: vec![], menu_after: false },
            Row { name: "pen stroke on the canvas, then a finger tap in the same place", menu: false,
                steps: [stroke(canvas), tap(1, canvas)].concat(),
                ui: vec![], content: vec![Down, Up], menu_after: false },
            Row { name: "pen hovering over the canvas, then a finger tap on far chrome works", menu: false,
                steps: [vec![Step::Pen(PenPhase::Hover, canvas)], tap(1, chrome)].concat(),
                ui: vec![(Touch, Down), (Touch, Up)], content: vec![], menu_after: false },
            Row { name: "pen hovering over chrome, then a finger tap in zone is suppressed", menu: false,
                steps: [vec![Step::Pen(PenPhase::Hover, chrome)], tap(1, [140.0, 480.0])].concat(),
                ui: vec![], content: vec![], menu_after: false },
            Row { name: "pen hovering over chrome, then a finger tap on far canvas reaches content silently", menu: false,
                steps: [vec![Step::Pen(PenPhase::Hover, chrome)], tap(1, canvas)].concat(),
                ui: vec![], content: vec![Down, Up], menu_after: false },
            Row { name: "pen leaves range over the canvas, then a finger tap on chrome", menu: false,
                steps: [vec![Step::Pen(PenPhase::Hover, canvas), Step::PenLeave], tap(1, chrome)].concat(),
                ui: vec![(Touch, Down), (Touch, Up)], content: vec![], menu_after: false },
            Row { name: "pen stroke, hover and exit over the canvas, then a finger tap on chrome", menu: false,
                steps: [stroke(canvas), vec![Step::Pen(PenPhase::Hover, canvas), Step::PenLeave], tap(1, chrome)].concat(),
                ui: vec![(Touch, Down), (Touch, Up)], content: vec![], menu_after: false },
            Row { name: "palm resting on the canvas before the pen, then a pen tap on chrome", menu: false,
                steps: [vec![Step::Finger(1, Down, canvas)], pen_tap(chrome), vec![Step::Finger(1, Up, canvas)]].concat(),
                ui: vec![(Pen, Down), (Pen, Up)], content: vec![Down, Cancel], menu_after: false },
            Row { name: "palm resting on chrome before the pen, then a pen tap on chrome", menu: false,
                steps: [vec![Step::Finger(1, Down, [40.0, 40.0])], pen_tap(chrome), vec![Step::Finger(1, Up, [40.0, 40.0])]].concat(),
                ui: vec![(Touch, Down), (Touch, Cancel), (Pen, Down), (Pen, Up)], content: vec![], menu_after: false },
            Row { name: "pen hovering over an open menu, then a palm in zone keeps menu open", menu: true,
                steps: [vec![Step::Pen(PenPhase::Hover, in_menu)], tap(1, near_menu)].concat(),
                ui: vec![], content: vec![], menu_after: true },
            Row { name: "pen hovering over an open menu, then a canvas tap outside the zone closes it", menu: true,
                steps: [vec![Step::Pen(PenPhase::Hover, in_menu)], tap(1, canvas)].concat(),
                ui: vec![], content: vec![], menu_after: false },
            Row { name: "pen leaves range over an open menu, then a finger tap outside it closes it", menu: true,
                steps: [vec![Step::Pen(PenPhase::Hover, in_menu), Step::PenLeave], tap(1, canvas)].concat(),
                ui: vec![], content: vec![], menu_after: false },
        ];
        for row in rows {
            let mut f = RouterFixture::new();
            if row.menu {
                f.publish_menu(9, Rect::new(100.0, 40.0, 120.0, 100.0), 1);
            }
            let mut content_phases = Vec::new();
            let mut ns = 0u64;
            for step in row.steps {
                ns += 10_000_000;
                let actions = match step {
                    Step::Pen(phase, at) => f.pen(7, phase, at, ns).1,
                    Step::PenLeave => f.send(RouterInput::ContactLeave { contact: 7, time_ns: ns }),
                    Step::Finger(slot, phase, at) => f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput {
                        slot, phase, position_logical: Some(at), press_grant: None, time: InputTimestamp::same(ns),
                    }] }),
                };
                content_phases.extend(content(&actions).into_iter().map(|touch| touch.phase));
            }
            let ui: Vec<_> = f.ui_rx.try_iter().filter_map(|message| match message {
                ShellUiMsg::Pointer { source, phase, .. } => Some((ctk::ContactLane::of(source), phase)),
                _ => None,
            }).collect();
            assert_eq!(ui, row.ui, "{}", row.name);
            assert_eq!(content_phases, row.content, "{}", row.name);
            assert_eq!(f.router.active_menu().is_some(), row.menu_after, "{}", row.name);
        }
    }

    fn present_phone_editor(shared: &RuntimeCore, scene_seq: u64, viewport: [f32; 2], edge_back: Option<crate::state::EditorEdgeBack>) {
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(viewport[0], viewport[1]), 1.0);
        scene.hit_regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build();
        shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: edge_back,
            platform: Arc::default(),
            scene_seq,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
    }

    fn back_gestures(rx: &mpsc::Receiver<ShellUiMsg>) -> Vec<BackGesturePhase> {
        rx.try_iter()
            .filter_map(|msg| match msg {
                ShellUiMsg::BackGesture { phase, .. } => Some(phase),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn editor_edge_back_commits_and_cancels_from_both_bare_edges_without_touching_content() {
        let viewport = [390.0, 844.0];
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) };
        for (start, claim, commit) in [
            ([2.0, 400.0], [20.0, 400.0], [80.0, 400.0]),
            ([388.0, 400.0], [370.0, 400.0], [310.0, 400.0]),
        ] {
            let mut f = RouterFixture::new();
            present_phone_editor(&f.shared, 1, viewport, Some(cfg.clone()));
            let mut content_touches = Vec::new();
            for (index, (phase, pos)) in [
                (PointerPhase::Down, start),
                (PointerPhase::Move, claim),
                (PointerPhase::Move, commit),
                (PointerPhase::Up, commit),
            ].into_iter().enumerate() {
                let ns = (index as u64 + 1) * 16_000_000;
                let actions = f.send(RouterInput::Touch {
                    scale: 2.0,
                    contacts: vec![TouchInput {
                        slot: 1,
                        phase,
                        position_logical: Some(pos),
                        press_grant: None,
                        time: InputTimestamp::same(ns),
                    }],
                });
                content_touches.extend(content(&actions));
            }
            assert!(content_touches.is_empty());
            let phases = back_gestures(&f.ui_rx);
            assert_eq!(phases.len(), 4);
            assert_eq!(phases[0], BackGesturePhase::Started);
            assert!(matches!(phases[1], BackGesturePhase::Progress(p) if p > 0.0 && p < 0.2));
            assert!(matches!(phases[2], BackGesturePhase::Progress(p) if p > 0.35 && p < 0.5));
            assert_eq!(phases[3], BackGesturePhase::Committed);

            let short = if start[0] < 100.0 { [24.0, 400.0] } else { [366.0, 400.0] };
            for (slot, base_ns, step_ns, touches) in [(2, 1_000_000_000, 500_000_000, &mut Vec::new()), (3, 4_000_000_000, 16_000_000, &mut content_touches)] {
                for (index, (phase, pos)) in [
                    (PointerPhase::Down, start),
                    (PointerPhase::Move, claim),
                    (PointerPhase::Move, short),
                    (PointerPhase::Up, short),
                ].into_iter().enumerate() {
                    let ns = base_ns + index as u64 * step_ns + if phase == PointerPhase::Up { 41_000_000 } else { 0 };
                    let actions = f.send(RouterInput::Touch {
                        scale: 2.0,
                        contacts: vec![TouchInput {
                            slot,
                            phase,
                            position_logical: Some(pos),
                            press_grant: None,
                            time: InputTimestamp::same(ns),
                        }],
                    });
                    touches.extend(content(&actions));
                }
                if slot == 2 {
                    assert!(touches.first().is_some_and(|touch| touch.phase == PointerPhase::Down && touch.time.event_ns == base_ns) && back_gestures(&f.ui_rx).is_empty(),
                        "a contact held past the long-press time before it moves goes to the canvas: {touches:?}");
                }
            }
            assert!(content_touches.is_empty());
            let cancel_phases = back_gestures(&f.ui_rx);
            assert_eq!(cancel_phases.first(), Some(&BackGesturePhase::Started));
            assert_eq!(cancel_phases.last(), Some(&BackGesturePhase::Cancelled));
            assert_eq!(
                cancel_phases.iter().filter(|p| matches!(p, BackGesturePhase::Committed | BackGesturePhase::Cancelled)).count(),
                1
            );
        }
    }

    #[test]
    fn editor_edge_back_yields_for_blocked_rects_pen_diagonal_and_tap() {
        let viewport = [390.0, 844.0];
        let slider = Rect::new(0.0, 200.0, 44.0, 200.0);
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: vec![slider], policy: ctk::GesturePolicy::logical(1.0) };

        let mut f = RouterFixture::new();
        present_phone_editor(&f.shared, 1, viewport, Some(cfg.clone()));
        let down = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([6.0, 260.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert_eq!(content(&down).len(), 1);
        assert_eq!(content(&down)[0].phase, PointerPhase::Down);
        assert!(back_gestures(&f.ui_rx).is_empty());

        let mut f_pen = RouterFixture::new();
        present_phone_editor(&f_pen.shared, 1, viewport, Some(cfg.clone()));
        let (pen_down, _) = f_pen.pen(7, PenPhase::Down, [2.0, 500.0], 10_000_000);
        let (pen_move, _) = f_pen.pen(7, PenPhase::Move, [60.0, 500.0], 20_000_000);
        let (pen_up, _) = f_pen.pen(7, PenPhase::Up, [80.0, 500.0], 30_000_000);
        assert!(pen_down);
        assert!(pen_move);
        assert!(pen_up);
        assert!(back_gestures(&f_pen.ui_rx).is_empty());

        let mut f_diag = RouterFixture::new();
        present_phone_editor(&f_diag.shared, 1, viewport, Some(cfg.clone()));
        let d1 = f_diag.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([4.0, 500.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert!(content(&d1).is_empty());
        let d2 = f_diag.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Move,
                position_logical: Some([10.0, 520.0]),
                press_grant: None,
                time: InputTimestamp::same(20_000_000),
            }],
        });
        let flushed = content(&d2);
        assert_eq!(flushed.len(), 2);
        assert_eq!((flushed[0].phase, flushed[0].position_physical), (PointerPhase::Down, [4.0, 500.0]));
        assert_eq!((flushed[1].phase, flushed[1].position_physical), (PointerPhase::Move, [10.0, 520.0]));
        assert!(back_gestures(&f_diag.ui_rx).is_empty());

        let mut f_tap = RouterFixture::new();
        present_phone_editor(&f_tap.shared, 1, viewport, Some(cfg));
        let t1 = f_tap.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([386.0, 500.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert!(content(&t1).is_empty());
        let t2 = f_tap.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Up,
                position_logical: Some([385.0, 500.0]),
                press_grant: None,
                time: InputTimestamp::same(20_000_000),
            }],
        });
        let tap_touches = content(&t2);
        assert_eq!(tap_touches.len(), 2);
        assert_eq!((tap_touches[0].phase, tap_touches[1].phase), (PointerPhase::Down, PointerPhase::Up));
        assert!(back_gestures(&f_tap.ui_rx).is_empty());
    }

    #[test]
    fn editor_edge_back_handles_second_touch_and_active_strokes() {
        let viewport = [390.0, 844.0];
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) };

        let mut f_armed = RouterFixture::new();
        present_phone_editor(&f_armed.shared, 1, viewport, Some(cfg.clone()));
        let a1 = f_armed.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([4.0, 400.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert!(content(&a1).is_empty());
        let a2 = f_armed.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2,
                phase: PointerPhase::Down,
                position_logical: Some([200.0, 400.0]),
                press_grant: None,
                time: InputTimestamp::same(20_000_000),
            }],
        });
        let yielded = content(&a2);
        assert_eq!(yielded.len(), 2);
        assert_eq!((yielded[0].phase, yielded[0].position_physical), (PointerPhase::Down, [4.0, 400.0]));
        assert_eq!((yielded[1].phase, yielded[1].position_physical), (PointerPhase::Down, [200.0, 400.0]));
        assert!(back_gestures(&f_armed.ui_rx).is_empty());

        let mut f_stroke = RouterFixture::new();
        present_phone_editor(&f_stroke.shared, 1, viewport, Some(cfg));
        let s1 = f_stroke.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([200.0, 400.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert_eq!(content(&s1).len(), 1);
        let s2 = f_stroke.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2,
                phase: PointerPhase::Down,
                position_logical: Some([4.0, 400.0]),
                press_grant: None,
                time: InputTimestamp::same(20_000_000),
            }],
        });
        assert_eq!(content(&s2).len(), 1);
        assert_eq!(content(&s2)[0].phase, PointerPhase::Down);
        assert!(back_gestures(&f_stroke.ui_rx).is_empty());
    }

    #[test]
    fn editor_edge_back_hands_its_first_finger_to_a_pinch_when_a_second_finger_lands() {
        use BackGesturePhase::{Cancelled, Committed, Progress, Started};
        use PointerPhase::{Down, Move, Up};
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) };
        let touch = |slot, phase, x: f32, ms: u64| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some([x, 400.0]), press_grant: None, time: InputTimestamp::same(ms * 1_000_000) }],
        };
        let play = |inputs: Vec<RouterInput>| {
            let mut f = RouterFixture::new();
            present_phone_editor(&f.shared, 1, [390.0, 844.0], Some(cfg.clone()));
            let delivered: Vec<_> = inputs.into_iter().flat_map(|input| content(&f.send(input))).collect();
            (delivered, back_gestures(&f.ui_rx))
        };
        let summary = |delivered: &[ContentTouch]| delivered.iter().map(|t| (t.id, t.phase, t.position_physical[0])).collect::<Vec<_>>();
        for inward in [5.0f32, 8.0, 11.0, 20.0, 60.0] {
            let (delivered, backs) = play(vec![
                touch(1, Down, 4.0, 10),
                touch(1, Move, 4.0 + inward / 2.0, 30),
                touch(1, Move, 4.0 + inward, 50),
                touch(2, Down, 200.0, 80),
                touch(1, Move, 14.0 + inward, 100),
                touch(2, Move, 300.0, 104),
                touch(1, Up, 14.0 + inward, 120),
                touch(2, Up, 300.0, 124),
            ]);
            assert_eq!(
                summary(&delivered),
                [(1, Down, 4.0), (1, Move, 4.0 + inward), (2, Down, 200.0), (1, Move, 14.0 + inward), (2, Move, 300.0), (1, Up, 14.0 + inward), (2, Up, 300.0)],
                "{inward} pt: both fingers reach content, the first with its own Down, so the pinch never sees a lone second finger",
            );
            assert_eq!(delivered[0].time.event_ns, 10_000_000, "{inward} pt");
            if inward > 6.0 {
                assert!(
                    matches!(backs.as_slice(), [Started, progress @ .., Cancelled] if progress.iter().all(|p| matches!(p, Progress(_)))),
                    "{inward} pt: {backs:?}",
                );
            } else {
                assert!(backs.is_empty(), "{inward} pt: {backs:?}");
            }
        }

        let (delivered, backs) = play(vec![
            touch(1, Down, 4.0, 10),
            touch(1, Move, 34.0, 30),
            touch(1, Move, 64.0, 50),
            touch(1, Up, 64.0, 60),
            touch(2, Down, 200.0, 80),
            touch(2, Move, 230.0, 100),
            touch(2, Up, 230.0, 120),
        ]);
        assert_eq!(summary(&delivered), [(2, Down, 200.0), (2, Move, 230.0), (2, Up, 230.0)]);
        assert!(matches!(backs.as_slice(), [Started, Progress(_), Progress(_), Committed]), "{backs:?}");
    }

    #[test]
    fn pointer_filter_routes_touch_halo_to_ui_and_pen_or_mouse_outside_thumb_to_content() {
        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let halo = hits.push(Rect::new(0.0, 200.0, 48.0, 48.0), true, None);
        hits.set_pointer_filter(halo, ctk_scene::HitPointerFilter::TouchOnly);
        let thumb = hits.push(Rect::new(0.0, 214.0, 20.0, 20.0), true, None);
        hits.set_pointer_filter(thumb, ctk_scene::HitPointerFilter::NonTouch);
        f.shared.ui.set_hit_regions(hits.build());

        let halo_only = [36.0, 224.0];
        let drawn_thumb = [10.0, 224.0];
        assert!(f.router.hits_ui(halo_only, ctk_scene::HitPointerKind::Touch));
        assert!(!f.router.hits_ui(halo_only, ctk_scene::HitPointerKind::Mouse));
        assert!(f.router.hits_ui(drawn_thumb, ctk_scene::HitPointerKind::Mouse));

        let touch_actions = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some(halo_only),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert!(content(&touch_actions).is_empty());
        assert!(matches!(
            f.ui_rx.try_recv(),
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { .. }, position_logical, .. })
                if position_logical == halo_only
        ));
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Up,
                position_logical: Some(halo_only),
                press_grant: None,
                time: InputTimestamp::same(20_000_000),
            }],
        });
        while f.ui_rx.try_recv().is_ok() {}

        let (pen_to_content, _) = f.pen(1, PenPhase::Down, halo_only, 30_000_000);
        assert!(pen_to_content);
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.pen(1, PenPhase::Up, halo_only, 40_000_000);
        while f.ui_rx.try_recv().is_ok() {}

        let (pen_thumb_to_content, _) = f.pen(1, PenPhase::Down, drawn_thumb, 50_000_000);
        assert!(!pen_thumb_to_content);
        assert!(matches!(
            f.ui_rx.try_recv(),
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 1 }, position_logical, .. })
                if position_logical == drawn_thumb
        ));
        let _ = f.pen(1, PenPhase::Up, drawn_thumb, 60_000_000);
        while f.ui_rx.try_recv().is_ok() {}

        let _ = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: halo_only,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            time: InputTimestamp::same(70_000_000),
        });
        while f.ui_rx.try_recv().is_ok() {}
        let mouse_halo_actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(80_000_000),
        });
        assert!(mouse_halo_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })));
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(90_000_000),
        });

        let _ = f.send(RouterInput::PointerMove {
            buttons: None,
            position_logical: drawn_thumb,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            time: InputTimestamp::same(100_000_000),
        });
        while f.ui_rx.try_recv().is_ok() {}
        let mouse_thumb_actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(110_000_000),
        });
        assert!(!mouse_thumb_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })));
        assert!(matches!(
            f.ui_rx.try_recv(),
            Ok(ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Mouse { button: MouseButton::Primary }, position_logical, .. })
                if position_logical == drawn_thumb
        ));
    }

    #[test]
    fn consuming_transient_and_menu_outside_presses_dismiss_once_and_swallow_through_release_for_all_devices() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();
        let opener_key = ctk_scene::SteerKey::hashed(1, b"test-consuming-opener");
        let publish_consuming = |f: &mut RouterFixture, generation| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            b.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
            let opener = b.push(Rect::new(20.0, 20.0, 40.0, 40.0), true, None);
            b.set_steer(opener, Some(opener_key));
            let body = b.push(Rect::new(64.0, 20.0, 120.0, 120.0), true, None);
            let id = ctk_scene::SurfaceId::popover(generation);
            b.set_surface(body, Some(id));
            let regions = b.build().with_surfaces(
                Arc::from([ctk_scene::SurfaceEntry::new(id, ctk_scene::SurfacePreset::POPUP_MODAL)
                    .with_steered_by(ctk_scene::SteerKeys::one(opener_key))]),
                8.0,
            );
            f.shared.ui.publish_presented_hits(generation, regions);
        };
        publish_consuming(&mut f, 30);
        f.send(pointer_enter([500.0, 400.0]));
        assert!(!f.router.try_secondary_click(PointerSource::Mouse { button: MouseButton::Secondary }, Some([500.0, 400.0]), mods, 10, |_| {}));
        assert_eq!(f.send(RouterInput::PointerButton {
            button: MouseButton::Secondary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(11),
        }), [RouterAction::ContentPointerHover(None)], "the dismissing press only withdraws the canvas hover");
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::SurfacesDismissed { ids, input_ns: 11, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(30)]));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.send(RouterInput::PointerMove { buttons: None, position_logical: [510.0, 400.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(12) }).is_empty());
        let _ = f.send(RouterInput::PointerButton {
            button: MouseButton::Secondary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(13),
        });
        assert!(matches!(f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(14),
        }).as_slice(), [RouterAction::ContentPointer { phase: PointerPhase::Down, .. }]),
            "the next mouse stroke starts on the canvas before the dismissed transient presents");
        let _ = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(15),
        });

        publish_consuming(&mut f, 31);
        f.ui_rx.try_iter().for_each(drop);
        let touch = |phase, pos, ns| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput {
            slot: 1, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ns),
        }] };
        assert!(content(&f.send(touch(PointerPhase::Down, [500.0, 400.0], 20))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.send(touch(PointerPhase::Move, [520.0, 400.0], 21)).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.send(touch(PointerPhase::Up, [520.0, 400.0], 22)).is_empty());
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::SurfacesDismissed { ids, input_ns: 22, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(31)]));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(matches!(content(&f.send(touch(PointerPhase::Down, [500.0, 400.0], 23))).as_slice(),
            [ContentTouch { phase: PointerPhase::Down, .. }]), "the next finger reaches the canvas");
        let _ = f.send(touch(PointerPhase::Up, [500.0, 400.0], 24));

        publish_consuming(&mut f, 32);
        f.ui_rx.try_iter().for_each(drop);
        assert_eq!(f.pen(5, PenPhase::Down, [500.0, 400.0], 30), (false, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(5, PenPhase::Move, [510.0, 400.0], 31), (false, vec![]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(5, PenPhase::Up, [510.0, 400.0], 32), (false, vec![]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::SurfacesDismissed { ids, input_ns: 32, .. } if ids.as_ref() == [ctk_scene::SurfaceId::popover(32)]));
        assert!(f.ui_rx.try_recv().is_err());
        assert_eq!(f.pen(5, PenPhase::Down, [510.0, 400.0], 33), (true, vec![]));
        assert_eq!(f.pen(5, PenPhase::Up, [515.0, 400.0], 34), (true, vec![]));

        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let header = regions.push(Rect::new(0.0, 0.0, 800.0, 36.0), true, None);
        regions.set_window_part(header, ctk_scene::WindowPart::Caption);
        let mut built = regions.build().with_surfaces(Arc::from([test_menu_surface(40, None)]), 8.0);
        built.4 = Some(ctk_scene::PresentedMenu {
            generation: 40,
            panes: Arc::from([
                ctk_scene::PresentedMenuPane { id: 1, rows_id: 100, outline: ctk_scene::PopupOutline::rectangular(Rect::new(40.0, 36.0, 120.0, 100.0)), rows: Arc::from([]) },
                ctk_scene::PresentedMenuPane { id: 2, rows_id: 200, outline: ctk_scene::PopupOutline::rectangular(Rect::new(120.0, 56.0, 120.0, 100.0)), rows: Arc::from([]) },
            ]),
        });
        f.shared.ui.set_hit_regions(built);
        assert_eq!(f.router.window_part_at([300.0, 10.0]), None, "window drag is blocked while a menu is open");
        f.send(RouterInput::Scroll {
            position_logical: Some([140.0, 70.0]), scale: 1.0, motion: ScrollMotion::pixels(ScrollSource::Wheel, [0.0, 18.0]), modifiers: mods, time_ns: 40,
        });
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::MenuGesture {
            generation: 40, rows_id: 200, gesture: PopupGesture::Scroll { pos: [140.0, 70.0], delta_y }, ..
        } if (delta_y - 18.0).abs() < 1e-4), "overlapping submenu pane wins and reports its rows_id");
        assert!(f.send(RouterInput::Scroll {
            position_logical: Some([600.0, 400.0]), scale: 1.0, motion: ScrollMotion::pixels(ScrollSource::Wheel, [0.0, 18.0]), modifiers: mods, time_ns: 41,
        }).is_empty(), "outside wheel does not scroll canvas while a menu is open");
        assert!(f.ui_rx.try_recv().is_err());
        f.send(pointer_enter([300.0, 10.0]));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::PointerHover { position_logical: Some([300.0, 10.0]), .. }));
        assert!(!f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(42),
        }).iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })));
        assert!(matches!(f.ui_rx.try_recv().unwrap(), ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::menu(40)]));
        assert_eq!(f.router.window_part_at([300.0, 10.0]), Some(ctk_scene::WindowPart::Caption),
            "window drag resumes once the menu is dismissed");
    }

    #[test]
    fn pen_side_button_outside_consuming_editor_and_nested_menu_dismisses_both() {
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();
        let opener_key = ctk_scene::SteerKey::hashed(1, b"test-editor-opener");
        let publish_chain = |f: &mut RouterFixture, editor_gen, menu_gen| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let opener = b.push(Rect::new(20.0, 20.0, 40.0, 40.0), true, None);
            b.set_steer(opener, Some(opener_key));
            let body = b.push(Rect::new(64.0, 20.0, 180.0, 160.0), true, None);
            let editor_id = ctk_scene::SurfaceId::popover(editor_gen);
            b.set_surface(body, Some(editor_id));
            let mut regions = b.build().with_surfaces(
                Arc::from([
                    ctk_scene::SurfaceEntry::new(editor_id, ctk_scene::SurfacePreset::POPUP_MODAL)
                        .with_steered_by(ctk_scene::SteerKeys::one(opener_key)),
                    test_menu_surface(menu_gen, Some(editor_id)),
                ]),
                8.0,
            );
            regions.4 = Some(ctk_scene::PresentedMenu {
                generation: menu_gen,
                panes: Arc::from([ctk_scene::PresentedMenuPane {
                    id: 1,
                    rows_id: 10,
                    outline: ctk_scene::PopupOutline::rectangular(Rect::new(120.0, 60.0, 140.0, 90.0)),
                    rows: Arc::from([(0, Rect::new(120.0, 60.0, 140.0, 30.0))]),
                }]),
            });
            f.shared.ui.set_live_surfaces(regions.surfaces().iter().map(|s| s.id).collect());
            f.shared.ui.publish_presented_hits(menu_gen, regions);
        };

        publish_chain(&mut f, 50, 51);
        assert!(f.router.has_consuming_popup());
        assert!(f.router.try_secondary_click(PointerSource::Pen { tool_id: 7 }, Some([500.0, 400.0]), mods, 100, |_| {}));
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, input_ns: 100, .. }
            if ids.as_ref() == [ctk_scene::SurfaceId::menu(51), ctk_scene::SurfaceId::popover(50)])));
        assert!(!f.router.has_consuming_popup());

        publish_chain(&mut f, 52, 53);
        f.ui_rx.try_iter().for_each(drop);
        assert!(f.router.try_secondary_click(PointerSource::Pen { tool_id: 7 }, Some([80.0, 40.0]), mods, 110, |_| {}));
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. }
            if ids.as_ref() == [ctk_scene::SurfaceId::menu(53)])),
            "pressing inside the consuming editor keeps the editor open and dismisses only the menu");
        assert!(f.router.has_consuming_popup());

        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let trig = regions.push(Rect::new(300.0, 100.0, 80.0, 30.0), true, None);
        regions.set_menu_trigger(trig, true);
        let mut built = regions.build().with_surfaces(
            Arc::from([test_menu_surface(54, None)]),
            8.0,
        );
        built.4 = Some(ctk_scene::PresentedMenu {
            generation: 54,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 10,
                outline: ctk_scene::PopupOutline::rectangular(Rect::new(100.0, 50.0, 120.0, 80.0)),
                rows: Arc::from([]),
            }]),
        });
        f.shared.ui.set_live_surfaces(built.surfaces().iter().map(|s| s.id).collect());
        f.shared.ui.publish_presented_hits(54, built);
        f.ui_rx.try_iter().for_each(drop);
        assert!(f.router.try_secondary_click(PointerSource::Pen { tool_id: 7 }, Some([340.0, 115.0]), mods, 120, |_| {}));
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. }
            if ids.as_ref() == [ctk_scene::SurfaceId::menu(54)])),
            "standalone pen side-button over another popup trigger must dismiss the open menu");
        assert!(!f.router.has_active_menu());
    }

    #[test]
    fn trackpad_pinch_over_live_menu_stays_blocked_until_dismissed() {
        let mut f = RouterFixture::new();
        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE)
            .build()
            .with_surfaces(Arc::from([test_menu_surface(60, None)]), 8.0);
        regions.4 = Some(ctk_scene::PresentedMenu {
            generation: 60,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 1,
                outline: ctk_scene::PopupOutline::rectangular(Rect::new(100.0, 50.0, 140.0, 120.0)),
                rows: Arc::from([]),
            }]),
        });
        f.shared.ui.set_live_surfaces(regions.surfaces().iter().map(|s| s.id).collect());
        f.shared.ui.publish_presented_hits(60, regions);

        let origin = [150.0, 90.0];
        let pinch = |phase| RouterInput::Pinch {
            phase,
            origin_logical: Some(origin),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: Some(1.2),
            rotation_radians: 0.0,
            time_ns: 10,
            explicit_end: true,
        };
        assert!(f.send(pinch(GesturePhase::Begin)).is_empty(), "pinch over a live menu must not reach the canvas");
        assert!(f.send(pinch(GesturePhase::Update)).is_empty());
        assert!(f.send(pinch(GesturePhase::End)).is_empty());

        f.shared.ui.set_live_surfaces(Vec::new());
        assert!(f.send(pinch(GesturePhase::Begin)).iter().any(|a| matches!(a, RouterAction::ContentPinch { phase: GesturePhase::Begin, .. })),
            "pinch at the same origin reaches the canvas once the menu is dismissed");
        let _ = f.send(pinch(GesturePhase::End));
    }

    #[test]
    fn trackpad_fingers_reach_the_canvas_only_when_they_land_over_it_and_are_cancelled_before_a_blur() {
        use PointerPhase::{Cancel, Down, Move, Up};
        let mut f = RouterFixture::new();
        let finger = |slot, phase, x: f32, ms: u64| RouterInput::TrackpadTouch { slot, phase, position_logical: [x, 50.], scale: 2., time_ns: ms * 1_000_000 };
        let hover = |x: f32| RouterInput::PointerMove { buttons: None, position_logical: [x, 90.], scale: 2., modifiers: KeyModifiers::default(), time: InputTimestamp::same(1) };
        let sent = |actions: &[RouterAction]| actions.iter().filter_map(|a| match a {
            RouterAction::ContentTrackpadTouch { id, phase, position_physical, .. } => Some((*id, *phase, *position_physical)),
            _ => None,
        }).collect::<Vec<_>>();
        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE)
            .build()
            .with_surfaces(Arc::from([test_menu_surface(60, None)]), 8.0);
        regions.4 = Some(ctk_scene::PresentedMenu {
            generation: 60,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 1,
                outline: ctk_scene::PopupOutline::rectangular(Rect::new(100.0, 50.0, 140.0, 120.0)),
                rows: Arc::from([]),
            }]),
        });
        f.shared.ui.set_live_surfaces(regions.surfaces().iter().map(|s| s.id).collect());
        f.shared.ui.publish_presented_hits(60, regions);

        let _ = f.send(hover(150.));
        assert!(sent(&f.send(finger(7, Down, 10., 1))).is_empty(), "fingers that land while the pointer is over a menu leave the canvas alone");
        let _ = f.send(hover(500.));
        for (slot, phase) in [(8, Down), (7, Move), (8, Move), (7, Up), (8, Up)] {
            assert!(sent(&f.send(finger(slot, phase, 20., 2))).is_empty(), "until every finger has lifted");
        }

        let ids: Vec<u64> = (7..10).map(|slot| {
            let down = sent(&f.send(finger(slot, Down, slot as f32, 3)));
            assert_eq!(down.iter().map(|d| (d.1, d.2)).collect::<Vec<_>>(), [(Down, [slot as f32 * 2., 100.])]);
            down[0].0
        }).collect();
        let _ = f.send(hover(150.));
        assert_eq!(sent(&f.send(finger(8, Move, 30., 4))), [(ids[1], Move, [60., 100.])], "a group keeps the canvas it landed on");
        assert_eq!(sent(&f.send(finger(7, Up, 7., 5))), [(ids[0], Up, [14., 100.])]);
        let blurred = f.send(RouterInput::WindowFocus { focused: false, scale: 2., time: InputTimestamp::same(6_000_000) });
        let mut cancelled = sent(&blurred);
        cancelled.sort_by_key(|c| c.0);
        assert_eq!(cancelled, [(ids[1], Cancel, [60., 100.]), (ids[2], Cancel, [18., 100.])]);
        assert!(matches!(blurred.last(), Some(RouterAction::ContentBlur)));
        assert!(sent(&f.send(finger(8, Move, 40., 7))).is_empty(), "a cancelled finger stays cancelled");
    }

    #[test]
    fn a_browser_pinch_made_by_the_touches_on_screen_leaves_navigation_to_those_touches() {
        use PointerPhase::{Down, Move, Up};
        let mut f = RouterFixture::new();
        f.shared.ui.publish_presented_hits(1, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        let finger = |slot, phase, x: f32, ms: u64| TouchInput { slot, phase, position_logical: Some([x, 300.]),
            press_grant: None, time: InputTimestamp::same(ms * 1_000_000) };
        let pinch = |phase, gesture_scale| RouterInput::Pinch {
            phase, origin_logical: None, delta_logical: [0.0, 0.0], scale_factor: 1.0, gesture_scale, rotation_radians: 0.0,
            time_ns: 10, explicit_end: true,
        };
        let pinches = |actions: &[RouterAction]| actions.iter().filter(|a| matches!(a, RouterAction::ContentPinch { .. })).count();
        let touches = |actions: &[RouterAction]| actions.iter().filter(|a| matches!(a, RouterAction::ContentTouch(_))).count();

        assert_eq!(touches(&f.send(RouterInput::touch_frame(1., vec![finger(0, Down, 400., 1), finger(1, Down, 600., 2)]).unwrap())), 1);
        assert_eq!(pinches(&f.send(pinch(GesturePhase::Begin, Some(1.0)))), 0, "Safari's gesturestart repeats the two fingers already on screen");
        for (ms, scale) in [(10, 1.25), (20, 1.5)] {
            let moved = f.send(RouterInput::touch_frame(1., vec![finger(0, Move, 500. - 100. * scale, ms), finger(1, Move, 500. + 100. * scale, ms)]).unwrap());
            assert_eq!(touches(&moved), 1, "the fingers keep driving the canvas");
            assert_eq!(pinches(&f.send(pinch(GesturePhase::Update, Some(scale)))), 0, "gesturechange must not zoom a second time");
        }
        let lifted = f.send(RouterInput::touch_frame(1., vec![finger(0, Up, 350., 30)]).unwrap());
        assert_eq!(touches(&lifted), 1);
        assert_eq!(pinches(&f.send(pinch(GesturePhase::End, None))), 0);
        assert_eq!(touches(&f.send(RouterInput::touch_frame(1., vec![finger(1, Up, 650., 31)]).unwrap())), 1);

        let trackpad = f.send(pinch(GesturePhase::Begin, Some(1.0)));
        assert_eq!(pinches(&trackpad), 1, "a trackpad pinch with no touches on screen still zooms");
        assert_eq!(pinches(&f.send(pinch(GesturePhase::Update, Some(1.5)))), 1);
        assert_eq!(pinches(&f.send(pinch(GesturePhase::End, None))), 1);
    }

    #[test]
    fn pinch_latches_its_starting_surface_and_rejects_orphaned_invalid_or_captured_ui_streams() {
        let mut f = RouterFixture::new();
        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        regions.push(Rect::new(0.0, 0.0, 200.0, 400.0), true, None);
        f.shared.ui.publish_presented_hits(1, regions.build());

        let pinch = |phase, origin, scale| RouterInput::Pinch {
            phase,
            origin_logical: Some(origin),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: scale,
            rotation_radians: 0.0,
            time_ns: 10,
            explicit_end: true,
        };

        assert!(f.send(pinch(GesturePhase::Update, [400.0, 200.0], Some(1.5))).is_empty());
        assert!(f.send(pinch(GesturePhase::End, [400.0, 200.0], Some(1.5))).is_empty());

        assert!(f.send(pinch(GesturePhase::Begin, [50.0, 200.0], Some(1.0))).is_empty());
        assert!(f.send(pinch(GesturePhase::Update, [400.0, 200.0], Some(1.5))).is_empty());
        assert!(f.send(pinch(GesturePhase::End, [400.0, 200.0], Some(1.5))).is_empty());

        assert_eq!(f.send(pinch(GesturePhase::Begin, [400.0, 200.0], Some(1.0))).len(), 1);
        assert_eq!(f.send(pinch(GesturePhase::Update, [50.0, 200.0], Some(1.5))).len(), 1);
        assert!(f.send(pinch(GesturePhase::Update, [50.0, 200.0], Some(f32::NAN))).is_empty());
        assert!(f.send(pinch(GesturePhase::Update, [50.0, 200.0], Some(0.0))).is_empty());
        let dup = f.send(pinch(GesturePhase::Begin, [400.0, 200.0], Some(1.0)));
        assert!(matches!(dup.as_slice(), [
            RouterAction::ContentPinch { phase: GesturePhase::Cancel, scale: 1.5, explicit_end: false, .. },
            RouterAction::ContentPinch { phase: GesturePhase::Begin, scale: 1.0, explicit_end: true, .. },
        ]));
        assert_eq!(f.send(pinch(GesturePhase::End, [400.0, 200.0], Some(1.0))).len(), 1);

        f.send(pointer_enter([50.0, 200.0]));
        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(10),
        });
        assert!(f.send(pinch(GesturePhase::Begin, [400.0, 200.0], Some(1.0))).is_empty());
        assert!(f.send(pinch(GesturePhase::Update, [400.0, 200.0], Some(1.5))).is_empty());
        assert!(f.send(pinch(GesturePhase::End, [400.0, 200.0], Some(1.5))).is_empty());

        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(20),
        });
        f.publish_menu(2, Rect::new(10.0, 10.0, 100.0, 80.0), 1);
        assert!(f.send(pinch(GesturePhase::Begin, [400.0, 200.0], Some(1.0))).is_empty());
        assert!(f.send(pinch(GesturePhase::End, [400.0, 200.0], Some(1.0))).is_empty());
    }

    #[test]
    fn pressed_ui_control_pins_selected_snapshot_atomically_across_concurrent_present() {
        let mut f = RouterFixture::new();
        let mut b1 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        b1.push(Rect::new(20.0, 20.0, 80.0, 40.0), true, None);
        f.shared.ui.publish_presented_hits(1, b1.build());

        let (start_pub_tx, start_pub_rx) = mpsc::channel();
        let (pub_done_tx, pub_done_rx) = mpsc::channel();
        let pub_shared = Arc::clone(&f.shared);
        let publisher = std::thread::spawn(move || {
            start_pub_rx.recv().unwrap();
            let mut b2 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            b2.push(Rect::new(200.0, 20.0, 80.0, 40.0), true, None);
            pub_shared.ui.publish_presented_hits(2, b2.build());
            pub_done_tx.send(()).unwrap();
        });

        let pinned_snap = f.shared.ui.classify_presented_scene(|snap| {
            assert_eq!(snap.scene_seq, 1);
            assert!(f.shared.ui.input_pins.try_lock().is_err(),
                "classify_presented_scene must hold input_pins across load, classify, and pin");
            start_pub_tx.send(()).unwrap();
            assert!(pub_done_rx.try_recv().is_err(),
                "real publisher must wait for input_pins before replacing scene 1");
            assert!(snap.regions.opaque_at([50.0, 40.0]));
            (Arc::clone(snap), true)
        });
        publisher.join().unwrap();
        pub_done_rx.recv().unwrap();

        let (latest, retain_from) = f.shared.ui.presentation();
        assert_eq!(latest.scene_seq, 2);
        assert_eq!(retain_from, 1, "frame 1 remains retained across frame 2 publication until unpinned");
        assert!(pinned_snap.regions.opaque_at([50.0, 40.0]));

        f.send(pointer_enter([240.0, 40.0]));
        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            time: InputTimestamp::same(13),
        });
        f.shared.ui.publish_presented_hits(3, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 1);
        f.shared.ui.unpin_scene(1, 1);
        let (latest2, retain2) = f.shared.ui.presentation();
        assert_eq!(latest2.scene_seq, 3);
        assert_eq!(retain2, 2, "after unpinning frame 1, retention advances to pinned frame 2");
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer {
            phase: PointerPhase::Down,
            presentation: Some(pres),
            ..
        } if pres.scene_seq == 2)));
        f.shared.ui.unpin_scene(2, 1);
        assert_eq!(f.shared.ui.presentation().1, 3, "after unpinning frame 2, retention advances to latest frame 3");
    }

    #[test]
    fn exclusive_touch_swallows_extra_touches_while_ordinary_ui_keeps_canvas_chords_and_edge_back() {
        use PointerPhase::{Down, Move, Up};
        for policy in [PalmPolicy::default(), PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false }] {
            let mut f = RouterFixture::new();
            f.shared.ui.set_palm(crate::state::PresentedPalm { policy, pen_seen: false });
            f.router.set_contact_policy(policy);
            let rail_key = ctk_scene::SteerKey::hashed(1, b"test-exclusive-rail");
            let mut builder = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let rail = builder.push(Rect::new(0.0, 0.0, 80.0, 900.0), true, None);
            builder.set_exclusive_touch(rail);
            builder.set_steer(rail, Some(rail_key));
            let _ordinary = builder.push(Rect::new(100.0, 0.0, 200.0, 900.0), true, None);
            let body = builder.push(Rect::new(310.0, 20.0, 120.0, 120.0), true, None);
            let pop_id = ctk_scene::SurfaceId::popover(99);
            builder.set_surface(body, Some(pop_id));
            let regions = builder.build().with_surfaces(
                Arc::from([ctk_scene::SurfaceEntry::new(pop_id, ctk_scene::SurfacePreset::POPUP_PASS_THROUGH)
                    .with_steered_by(ctk_scene::SteerKeys::one(rail_key))]),
                8.0,
            );
            f.shared.ui.publish_presented_hits(99, regions);
            let touch = |slot, phase, pos, ns| RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ns) }],
            };

            assert!(content(&f.send(touch(0, Down, [40.0, 50.0], 10))).is_empty());
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, source: PointerSource::Touch { .. }, .. })));

            let extra_canvas = f.send(touch(1, Down, [600.0, 400.0], 20));
            assert!(content(&extra_canvas).is_empty(), "{policy:?}: extra finger on canvas must not paint while exclusive rail is held");
            assert!(f.ui_rx.try_recv().is_err(), "{policy:?}: extra finger on canvas must neither dismiss transient nor reach UI");
            assert!(content(&f.send(touch(1, Move, [640.0, 420.0], 30))).is_empty());
            assert!(!f.router.arbiter.is_touch_suppressed(2), "{policy:?}: swallowing extra touch stays separate from palm suppression");

            let extra_ui = f.send(touch(2, Down, [150.0, 100.0], 32));
            assert!(content(&extra_ui).is_empty());
            assert!(f.ui_rx.try_recv().is_err(), "{policy:?}: extra finger on another UI control is ignored while exclusive rail is held");
            let _ = f.send(touch(2, Up, [150.0, 100.0], 35));
            assert!(f.ui_rx.try_recv().is_err());

            assert!(content(&f.send(touch(0, Up, [40.0, 80.0], 40))).is_empty());
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Up, source: PointerSource::Touch { .. }, .. })));

            assert!(content(&f.send(touch(1, Move, [660.0, 430.0], 50))).is_empty(), "{policy:?}: ignored finger stays ignored after rail lifts");
            assert!(content(&f.send(touch(1, Up, [660.0, 430.0], 60))).is_empty());
            assert!(f.ui_rx.try_recv().is_err());

            let after_lift = f.send(touch(3, Down, [600.0, 400.0], 70));
            assert!(matches!(content(&after_lift).as_slice(), [ContentTouch { phase: Down, .. }]), "{policy:?}: fresh canvas touch works after rail lifts");
            assert!(f.ui_rx.try_recv().is_err());
            let _ = f.send(touch(3, Up, [600.0, 400.0], 80));
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::popover(99)]));

            assert!(content(&f.send(touch(4, Down, [150.0, 100.0], 90))).is_empty());
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, source: PointerSource::Touch { .. }, .. })));
            let ordinary_canvas = f.send(touch(5, Down, [600.0, 400.0], 95));
            assert!(
                matches!(content(&ordinary_canvas).as_slice(), [ContentTouch { phase: Down, .. }]),
                "{policy:?}: held ordinary UI control must still let a canvas touch through",
            );
            let _ = f.send(touch(5, Up, [600.0, 400.0], 100));
            let _ = f.send(touch(4, Up, [150.0, 100.0], 105));
            while f.ui_rx.try_recv().is_ok() {}

            assert!(content(&f.send(touch(6, Down, [140.0, 100.0], 120))).is_empty());
            assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, source: PointerSource::Touch { .. }, .. })));
            assert!(content(&f.send(touch(7, Down, [240.0, 100.0], 125))).is_empty());
            assert!(
                matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, source: PointerSource::Touch { .. }, .. })),
                "{policy:?}: second touch on ordinary UI still reaches UI for two-finger chords",
            );
            let _ = f.send(touch(6, Up, [140.0, 100.0], 130));
            let _ = f.send(touch(7, Up, [240.0, 100.0], 135));
            while f.ui_rx.try_recv().is_ok() {}
        }

        let mut f_back = RouterFixture::new();
        let viewport = [390.0, 844.0];
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) };
        let mut back_scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(viewport[0], viewport[1]), 1.0);
        let mut back_hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let back_rail = back_hits.push(Rect::new(340.0, 200.0, 50.0, 200.0), true, None);
        back_hits.set_exclusive_touch(back_rail);
        back_scene.hit_regions = back_hits.build();
        f_back.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: Some(cfg),
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: back_scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
        let btouch = |slot, phase, pos, ns| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ns) }],
        };
        assert!(content(&f_back.send(btouch(1, Down, [4.0, 400.0], 10_000_000))).is_empty());
        assert!(content(&f_back.send(btouch(1, Move, [24.0, 400.0], 20_000_000))).is_empty());
        let handed = content(&f_back.send(btouch(2, Down, [200.0, 400.0], 30_000_000)));
        assert_eq!(
            handed.iter().map(|c| (c.phase, c.position_physical[0])).collect::<Vec<_>>(),
            vec![(Down, 4.0), (Move, 24.0), (Down, 200.0)],
            "release_edge_back_for_second_touch must hand claimed Back finger back to content alongside second finger",
        );
        let phases = back_gestures(&f_back.ui_rx);
        assert_eq!(phases.first(), Some(&BackGesturePhase::Started));
        assert_eq!(phases.last(), Some(&BackGesturePhase::Cancelled));
        let _ = f_back.send(btouch(1, Up, [24.0, 400.0], 40_000_000));
        let _ = f_back.send(btouch(2, Up, [200.0, 400.0], 45_000_000));
        while f_back.ui_rx.try_recv().is_ok() {}

        assert!(content(&f_back.send(btouch(3, Down, [360.0, 300.0], 60_000_000))).is_empty());
        assert!(matches!(f_back.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, .. })));
        assert!(content(&f_back.send(btouch(4, Down, [4.0, 400.0], 70_000_000))).is_empty());
        assert!(content(&f_back.send(btouch(4, Move, [40.0, 400.0], 80_000_000))).is_empty());
        assert!(content(&f_back.send(btouch(4, Up, [40.0, 400.0], 90_000_000))).is_empty());
        assert!(back_gestures(&f_back.ui_rx).is_empty(), "edge touch while exclusive rail is held must be swallowed and not arm Back");
        let _ = f_back.send(btouch(3, Up, [360.0, 300.0], 95_000_000));
        while f_back.ui_rx.try_recv().is_ok() {}

        assert!(content(&f_back.send(btouch(5, Down, [4.0, 400.0], 110_000_000))).is_empty());
        assert!(content(&f_back.send(btouch(5, Move, [24.0, 400.0], 120_000_000))).is_empty());
        let handed_on_rail = content(&f_back.send(btouch(6, Down, [360.0, 300.0], 130_000_000)));
        assert_eq!(
            handed_on_rail.iter().map(|c| (c.phase, c.position_physical[0])).collect::<Vec<_>>(),
            vec![(Down, 4.0), (Move, 24.0)],
            "second finger landing on exclusive rail still releases claimed edge Back finger to content",
        );
        assert!(content(&f_back.send(btouch(7, Down, [200.0, 400.0], 140_000_000))).is_empty(),
            "third finger on canvas is swallowed once rail holds exclusive touch");
        let _ = f_back.send(btouch(7, Up, [200.0, 400.0], 145_000_000));
        let _ = f_back.send(btouch(6, Up, [360.0, 300.0], 150_000_000));
        let _ = f_back.send(btouch(5, Up, [24.0, 400.0], 155_000_000));
    }

    #[test]
    fn finger_on_left_chrome_works_while_pen_hovers_on_right() {
        let mut f = RouterFixture::new();
        let ms = 1_000_000u64;
        let sample = content_input::Sample {
            position: [900.0, 450.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 100 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let norm = f.normalizers.entry(7).or_default();
        let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.ui_rx.try_iter().count();

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([60.0, 450.0]),
                press_grant: None, time: InputTimestamp::same(120 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Move, position_logical: Some([60.0, 400.0]),
                press_grant: None, time: InputTimestamp::same(140 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Up, position_logical: Some([60.0, 400.0]),
                press_grant: None, time: InputTimestamp::same(160 * ms),
            }],
        });
        let phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(phases, vec![PointerPhase::Down, PointerPhase::Move, PointerPhase::Up],
            "finger on left control must reach UI while right-tilted pen hovers on right");
    }

    #[test]
    fn a_resting_palm_keeps_its_zone_after_hover_exit_until_it_lifts() {
        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 1200.0, 900.0), true, None);
        f.shared.ui.set_hit_regions(hits.build());
        let ms = 1_000_000u64;
        let sample = content_input::Sample {
            position: [700.0, 450.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 100 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let norm = f.normalizers.entry(7).or_default();
        let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.ui_rx.try_iter().count();

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([780.0, 520.0]),
                press_grant: None, time: InputTimestamp::same(120 * ms),
            }],
        });
        let _ = f.send(RouterInput::ContactLeave { contact: 7, time_ns: 200 * ms });
        let _ = f.ui_rx.try_iter().count();

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Down, position_logical: Some([790.0, 530.0]),
                press_grant: None, time: InputTimestamp::same(1_700 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Up, position_logical: Some([790.0, 530.0]),
                press_grant: None, time: InputTimestamp::same(1_720 * ms),
            }],
        });
        let leaked: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert!(leaked.is_empty(), "a resting palm must keep its zone after hover exit: {leaked:?}");

        let anchor_actions = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Move, position_logical: Some([785.0, 525.0]),
                press_grant: None, time: InputTimestamp::same(1_750 * ms),
            }],
        });
        assert!(anchor_actions.is_empty(), "resting palm anchor must not emit content touch or pinch");

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Up, position_logical: Some([780.0, 520.0]),
                press_grant: None, time: InputTimestamp::same(1_800 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 3, phase: PointerPhase::Down, position_logical: Some([790.0, 530.0]),
                press_grant: None, time: InputTimestamp::same(1_810 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 3, phase: PointerPhase::Up, position_logical: Some([790.0, 530.0]),
                press_grant: None, time: InputTimestamp::same(1_820 * ms),
            }],
        });
        let after: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(after, vec![PointerPhase::Down, PointerPhase::Up], "the zone ends as the palm lifts");
    }

    #[test]
    fn android_hover_exit_frees_the_palm_zone_immediately_and_cancels_the_button_on_finger_blur_other_pen_or_timeout() {
        use content_input::PressButton;
        let ms = 1_000_000u64;
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None });
        let take_pen_buttons = |f: &mut RouterFixture| -> Vec<(PressButton, bool)> {
            f.ui_rx.try_iter().filter_map(|msg| match msg {
                ShellUiMsg::PenButton { button, canceled, .. } => Some((button, canceled)),
                _ => None,
            }).collect()
        };
        let hover_with = |f: &mut RouterFixture, tool_id: u64, button: PressButton, pos: [f32; 2], time_ns: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
                time_ns, phase: PenPhase::Hover, estimate: None,
            };
            let norm = f.normalizers.entry(tool_id).or_default();
            let batch = test_batch_with(norm, tool_id, button, BatchKind::Real, &[sample]);
            let _ = f.send(contact(batch));
        };

        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 1200.0, 900.0), true, None);
        f.shared.ui.set_hit_regions(hits.build());
        hover_with(&mut f, 7, PressButton::Middle, [700.0, 450.0], 100 * ms);
        assert_eq!(take_pen_buttons(&mut f), vec![(PressButton::Middle, false)]);
        let _ = f.send(RouterInput::ContactHoverExit { contact: 7, time_ns: 110 * ms });
        assert!(take_pen_buttons(&mut f).is_empty());
        assert_eq!(f.router.next_deadline_ns(), Some(160 * ms));

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([780.0, 520.0]),
                press_grant: None, time: InputTimestamp::same(111 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Up, position_logical: Some([780.0, 520.0]),
                press_grant: None, time: InputTimestamp::same(115 * ms),
            }],
        });
        let mut touch_phases = Vec::new();
        let mut pen_buttons = Vec::new();
        for msg in f.ui_rx.try_iter() {
            match msg {
                ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => touch_phases.push(phase),
                ShellUiMsg::PenButton { button, canceled, .. } => pen_buttons.push((button, canceled)),
                _ => {}
            }
        }
        assert_eq!(touch_phases, vec![PointerPhase::Down, PointerPhase::Up], "finger in old palm zone works immediately after hover exit");
        assert_eq!(pen_buttons, vec![(PressButton::Primary, true)], "new finger cancels waiting side button at once");
        assert_eq!(f.router.next_deadline_ns(), None);

        let mut timeout = RouterFixture::new();
        hover_with(&mut timeout, 7, PressButton::Middle, [600.0, 400.0], 100 * ms);
        assert_eq!(take_pen_buttons(&mut timeout), vec![(PressButton::Middle, false)]);
        let _ = timeout.send(RouterInput::ContactHoverExit { contact: 7, time_ns: 110 * ms });
        assert_eq!(timeout.router.next_deadline_ns(), Some(160 * ms));
        let _ = timeout.send(RouterInput::Tick { time_ns: 159 * ms });
        assert!(take_pen_buttons(&mut timeout).is_empty());
        let _ = timeout.send(RouterInput::Tick { time_ns: 160 * ms });
        assert_eq!(take_pen_buttons(&mut timeout), vec![(PressButton::Primary, true)]);
        assert_eq!(timeout.router.next_deadline_ns(), None);

        let mut blur = RouterFixture::new();
        hover_with(&mut blur, 7, PressButton::Secondary, [600.0, 400.0], 100 * ms);
        assert_eq!(take_pen_buttons(&mut blur), vec![(PressButton::Secondary, false)]);
        let _ = blur.send(RouterInput::ContactHoverExit { contact: 7, time_ns: 110 * ms });
        let _ = blur.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(112 * ms) });
        assert_eq!(take_pen_buttons(&mut blur), vec![(PressButton::Primary, true)]);
        assert_eq!(blur.router.next_deadline_ns(), None);

        let mut other = RouterFixture::new();
        hover_with(&mut other, 7, PressButton::Middle, [600.0, 400.0], 100 * ms);
        assert_eq!(take_pen_buttons(&mut other), vec![(PressButton::Middle, false)]);
        let _ = other.send(RouterInput::ContactHoverExit { contact: 7, time_ns: 110 * ms });
        hover_with(&mut other, 9, PressButton::Primary, [400.0, 300.0], 112 * ms);
        assert_eq!(take_pen_buttons(&mut other), vec![(PressButton::Primary, true)]);
        assert_eq!(other.router.next_deadline_ns(), None);

        let mut desktop = RouterFixture::new();
        hover_with(&mut desktop, 7, PressButton::Middle, [600.0, 400.0], 100 * ms);
        assert_eq!(take_pen_buttons(&mut desktop), vec![(PressButton::Middle, false)]);
        let _ = desktop.send(RouterInput::ContactLeave { contact: 7, time_ns: 110 * ms });
        assert_eq!(take_pen_buttons(&mut desktop), vec![(PressButton::Primary, true)]);
        assert_eq!(desktop.router.next_deadline_ns(), None);
    }

    #[test]
    fn android_hover_exit_then_same_time_pen_down_keeps_side_button_pressed_once_for_canvas_and_quick_menu() {
        use content_input::PressButton;
        let ms = 1_000_000u64;
        let contact = |batch| RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None });
        let take_pen_buttons = |f: &mut RouterFixture| -> Vec<(PressButton, bool)> {
            f.ui_rx.try_iter().filter_map(|msg| match msg {
                ShellUiMsg::PenButton { button, canceled, .. } => Some((button, canceled)),
                _ => None,
            }).collect()
        };

        let mut canvas = RouterFixture::new();
        let mut pen = ContactNormalizer::new();
        let _ = canvas.send(contact(test_batch_with(&mut pen, 7, PressButton::Middle, BatchKind::Real, &[test_sample(PenPhase::Hover, [600.0, 400.0], 100 * ms)])));
        assert_eq!(take_pen_buttons(&mut canvas), vec![(PressButton::Middle, false)]);
        let _ = canvas.send(RouterInput::ContactHoverExit { contact: 7, time_ns: 110 * ms });
        assert!(take_pen_buttons(&mut canvas).is_empty());
        let down = test_batch_with(&mut pen, 7, PressButton::Middle, BatchKind::Real, &[test_sample(PenPhase::Down, [600.0, 400.0], 110 * ms)]);
        let actions = canvas.send(contact(down));
        assert!(matches!(actions.as_slice(), [RouterAction::ContentContact { batch, .. }] if batch.button() == PressButton::Middle));
        assert!(take_pen_buttons(&mut canvas).is_empty(), "same-time pen down keeps canvas button pressed once");
        assert_eq!(canvas.router.next_deadline_ns(), None);

        let mut quick = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 1200.0, 900.0), true, None);
        quick.shared.ui.set_hit_regions(hits.build());
        let mut pen2 = ContactNormalizer::new();
        let _ = quick.send(contact(test_batch_with(&mut pen2, 8, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Hover, [500.0, 400.0], 100 * ms)])));
        assert_eq!(take_pen_buttons(&mut quick), vec![(PressButton::Secondary, false)]);
        let _ = quick.send(RouterInput::ContactHoverExit { contact: 8, time_ns: 110 * ms });
        assert!(take_pen_buttons(&mut quick).is_empty());
        let _ = quick.send(contact(test_batch_with(&mut pen2, 8, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [500.0, 400.0], 110 * ms)])));
        let _ = quick.send(contact(test_batch_with(&mut pen2, 8, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Up, [500.0, 400.0], 120 * ms)])));
        assert!(take_pen_buttons(&mut quick).is_empty(), "same-time pen down over quick menu keeps button pressed once");
        assert_eq!(quick.router.next_deadline_ns(), None);
        let _ = quick.send(contact(test_batch_with(&mut pen2, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [500.0, 400.0], 130 * ms)])));
        assert_eq!(take_pen_buttons(&mut quick), vec![(PressButton::Primary, false)]);
    }

    #[test]
    fn two_fingers_in_the_palm_zone_reach_the_canvas_as_soon_as_the_pen_is_away() {
        let ms = 1_000_000u64;
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let fingers = [(1, [760.0, 510.0]), (2, [800.0, 530.0])];
        for hovers in [false, true] {
            let mut f = RouterFixture::new();
            let _ = f.pen(7, PenPhase::Down, [700.0, 450.0], 100 * ms);
            let _ = f.pen(7, PenPhase::Up, [700.0, 450.0], 200 * ms);
            if hovers {
                let _ = f.pen(7, PenPhase::Hover, [700.0, 450.0], 205 * ms);
                for (slot, pos) in fingers { assert!(content(&f.send(touch(slot, PointerPhase::Down, pos, 210))).is_empty(), "the pen still hovers"); }
                for (slot, pos) in fingers { assert!(content(&f.send(touch(slot, PointerPhase::Up, pos, 220))).is_empty()); }
                let _ = f.send(RouterInput::ContactLeave { contact: 7, time_ns: 225 * ms });
            }
            for (phase, at) in [(PointerPhase::Down, 230), (PointerPhase::Up, 300)] {
                for (slot, pos) in fingers {
                    let delivered = content(&f.send(touch(slot, phase, pos, at)));
                    assert_eq!(delivered.iter().map(|t| t.phase).collect::<Vec<_>>(), [phase], "hovers {hovers}");
                }
            }
        }
    }

    #[test]
    fn fingers_on_canvas_outside_zone_reach_content_during_pen_hover() {
        let mut f = RouterFixture::new();
        let ms = 1_000_000u64;
        let sample = content_input::Sample {
            position: [950.0, 450.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 100 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let norm = f.normalizers.entry(7).or_default();
        let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));

        let down = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![
                TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([400.0, 400.0]), press_grant: None, time: InputTimestamp::same(120 * ms) },
                TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([500.0, 400.0]), press_grant: None, time: InputTimestamp::same(125 * ms) },
            ],
        });
        let touches = content(&down);
        assert_eq!(touches.len(), 2, "two fingers outside palm zone must reach canvas during pen hover");
    }

    #[test]
    fn windows_effective_dpi_uses_nominal_palm_radius_not_scaled_dpi() {
        let mut f = RouterFixture::new();
        f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
            size: crate::state::SurfaceSize::Physical([3000, 2100]),
            scale: 1.5,
            screen: Some(crate::state::ScreenMetrics { extent: [3000, 2100], ppi: Some(144.0), physical_ppi: None }),
            ..Default::default()
        }));
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 2000.0, 1400.0), true, None);
        f.shared.ui.set_hit_regions(hits.build());
        let ms = 1_000_000u64;
        let sample = content_input::Sample {
            position: [1500.0, 1050.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 100 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let norm = f.normalizers.entry(7).or_default();
        let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.5, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.ui_rx.try_iter().count();
        let _ = f.send(RouterInput::Touch {
            scale: 1.5,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([1480.0, 700.0]),
                press_grant: None, time: InputTimestamp::same(120 * ms),
            }],
        });
        let leaked: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert!(leaked.is_empty(), "480 pt right of tip must stay inside nominal 528 pt radius even with 144 scaled Windows DPI: {leaked:?}");
    }

    #[test]
    fn touch_cancel_all_ends_the_palm_zone_of_a_resting_palm() {
        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 1200.0, 900.0), true, None);
        f.shared.ui.set_hit_regions(hits.build());
        let ms = 1_000_000u64;
        let sample = content_input::Sample {
            position: [700.0, 450.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 100 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let norm = f.normalizers.entry(7).or_default();
        let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([760.0, 510.0]),
                press_grant: None, time: InputTimestamp::same(120 * ms),
            }],
        });
        let _ = f.send(RouterInput::ContactLeave { contact: 7, time_ns: 150 * ms });
        let _ = f.send(RouterInput::TouchCancelAll { scale: 1.0, time: InputTimestamp::same(1_650 * ms) });
        let _ = f.ui_rx.try_iter().count();
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Down, position_logical: Some([760.0, 510.0]),
                press_grant: None, time: InputTimestamp::same(1_750 * ms),
            }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Up, position_logical: Some([760.0, 510.0]),
                press_grant: None, time: InputTimestamp::same(1_770 * ms),
            }],
        });
        let delivered: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(delivered, vec![PointerPhase::Down, PointerPhase::Up], "no palm rests after TouchCancelAll");
    }

    #[test]
    fn ignored_chrome_touch_does_not_cancel_editor_edge_back() {
        let mut f = RouterFixture::new();
        f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
            size: crate::state::SurfaceSize::Physical([390, 844]),
            scale: 1.0,
            ..Default::default()
        }));
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(300.0, 40.0, 64.0, 64.0), true, None);
        let snap = crate::state::PresentedHitSnapshot {
            scene_seq: 1,
            regions: Arc::new(hits.build()),
            viewport: Some(ctk_scene::Size::new(390.0, 844.0)),
            editor_edge_back: Some(crate::state::EditorEdgeBack {
                insets: [0.0, 0.0],
                blocked: Vec::new(),
                policy: ctk::GesturePolicy::logical(1.0),
            }),
            ..Default::default()
        };
        f.shared.ui.presented_hits.store(Arc::new(snap));
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: true },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([2.0, 400.0]), press_grant: None, time: InputTimestamp::same(10 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Move, position_logical: Some([30.0, 400.0]), press_grant: None, time: InputTimestamp::same(30 * ms) }],
        });
        let _ = f.ui_rx.try_iter().count();
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([332.0, 72.0]), press_grant: None, time: InputTimestamp::same(50 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Move, position_logical: Some([120.0, 400.0]), press_grant: None, time: InputTimestamp::same(70 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([120.0, 400.0]), press_grant: None, time: InputTimestamp::same(90 * ms) }],
        });
        let phases = back_gestures(&f.ui_rx);
        assert!(phases.contains(&BackGesturePhase::Committed), "an ignored chrome touch must not cancel an active editor edge Back drag: {phases:?}");
    }

    #[test]
    fn claimed_edge_back_commits_past_ignored_or_anchor_and_hands_off_to_pinch() {
        use BackGesturePhase::{Cancelled, Committed, Progress, Started};
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let setup = |ignore_controls: bool| {
            let f = RouterFixture::new();
            f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
                size: crate::state::SurfaceSize::Logical([390, 844]),
                scale: 1.0,
                ..Default::default()
            }));
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            hits.push(Rect::new(300.0, 40.0, 64.0, 64.0), true, None);
            let snap = crate::state::PresentedHitSnapshot {
                scene_seq: 1,
                regions: Arc::new(hits.build()),
                viewport: Some(ctk_scene::Size::new(390.0, 844.0)),
                editor_edge_back: Some(crate::state::EditorEdgeBack {
                    insets: [0.0, 0.0],
                    blocked: Vec::new(),
                    policy: ctk::GesturePolicy::logical(1.0),
                }),
                ..Default::default()
            };
            f.shared.ui.presented_hits.store(Arc::new(snap));
            f.shared.ui.set_palm(crate::state::PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: ignore_controls },
                pen_seen: true,
            });
            f
        };
        let touch = |slot, phase, pos: [f32; 2], time_ms: u64| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(time_ms * ms) }],
        };

        let mut f = setup(true);
        assert!(content(&f.send(touch(1, Down, [4.0, 400.0], 10))).is_empty());
        assert!(content(&f.send(touch(1, Move, [12.0, 400.0], 30))).is_empty());
        assert!(content(&f.send(touch(2, Down, [332.0, 72.0], 50))).is_empty());
        assert!(content(&f.send(touch(1, Move, [120.0, 400.0], 70))).is_empty());
        assert!(content(&f.send(touch(1, Up, [120.0, 400.0], 90))).is_empty());
        let ignored_backs = back_gestures(&f.ui_rx);
        assert!(matches!(ignored_backs.as_slice(), [Started, progress @ .., Committed] if !progress.is_empty() && progress.iter().all(|p| matches!(p, Progress(_)))),
            "8 pt claimed Back must still commit past an ignored chrome touch: {ignored_backs:?}");

        let mut f = setup(false);
        let hover = content_input::Sample { position: [220.0, 380.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: 5 * ms, phase: PenPhase::Hover, estimate: None };
        let batch = test_batch_with(f.normalizers.entry(1).or_default(), 1, content_input::PressButton::Primary, BatchKind::Real, &[hover]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(content(&f.send(touch(1, Down, [4.0, 400.0], 10))).is_empty());
        assert!(content(&f.send(touch(1, Move, [12.0, 400.0], 30))).is_empty());
        assert!(content(&f.send(touch(2, Down, [300.0, 440.0], 50))).is_empty());
        assert!(content(&f.send(touch(1, Move, [120.0, 400.0], 70))).is_empty());
        assert!(content(&f.send(touch(1, Up, [120.0, 400.0], 90))).is_empty());
        let anchor_backs = back_gestures(&f.ui_rx);
        assert!(matches!(anchor_backs.as_slice(), [Started, progress @ .., Committed] if !progress.is_empty() && progress.iter().all(|p| matches!(p, Progress(_)))),
            "8 pt claimed Back must still commit past an in-zone palm anchor: {anchor_backs:?}");

        let mut f = setup(false);
        let hover = content_input::Sample { position: [340.0, 120.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: 10 * ms, phase: PenPhase::Hover, estimate: None };
        let batch = test_batch_with(f.normalizers.entry(2).or_default(), 2, content_input::PressButton::Primary, BatchKind::Real, &[hover]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.send(RouterInput::ContactLeave { contact: 2, time_ns: 20 * ms });
        let mut delivered = Vec::new();
        for input in [
            touch(1, Down, [4.0, 400.0], 50),
            touch(1, Move, [12.0, 400.0], 80),
            touch(2, Down, [240.0, 400.0], 1_200),
            touch(1, Move, [22.0, 400.0], 1_220),
            touch(2, Move, [340.0, 400.0], 1_224),
            touch(1, Up, [22.0, 400.0], 1_240),
            touch(2, Up, [340.0, 400.0], 1_244),
        ] {
            delivered.extend(content(&f.send(input)));
        }
        let backs = back_gestures(&f.ui_rx);
        assert!(matches!(backs.as_slice(), [Started, progress @ .., Cancelled] if !progress.is_empty() && progress.iter().all(|p| matches!(p, Progress(_)))),
            "admitted second canvas finger must emit exactly one Cancelled on claimed Back: {backs:?}");
        let summary: Vec<_> = delivered.iter().map(|t| (t.id, t.phase, t.position_physical[0])).collect();
        assert_eq!(
            summary,
            [
                (1, Down, 4.0),
                (1, Move, 12.0),
                (2, Down, 240.0),
                (1, Move, 22.0),
                (2, Move, 340.0),
                (1, Up, 22.0),
                (2, Up, 340.0),
            ],
            "claimed Back handoff must preserve the original Down position and time for both fingers",
        );
        assert_eq!(delivered[0].time.event_ns, 50 * ms);
    }

    #[test]
    fn ignored_chrome_tap_does_not_leak_presentation_pin_while_preserving_concurrent_pins() {
        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(20.0, 20.0, 80.0, 40.0), true, None);
        f.shared.ui.publish_presented_hits(1, hits.build());
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: true },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let _ = f.shared.ui.pin_presented_scene_at([50.0, 40.0]).expect("concurrent legitimate pin on scene 1");
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(10 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(30 * ms) }],
        });
        assert!(f.ui_rx.try_iter().next().is_none(), "ignored chrome tap must not reach UI");
        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        f.shared.ui.publish_presented_hits(3, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 1, "concurrent legitimate pin on scene 1 must survive until its own delivery");
        f.shared.ui.unpin_scene(1, 1);
        assert_eq!(f.shared.ui.presentation().1, 3, "ignored chrome tap must not leak a presentation pin on scene 1");
    }

    #[test]
    fn orphan_contact_leave_does_not_activate_ignore_fingers_before_first_pen_use() {
        let mut f = RouterFixture::new();
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(20.0, 20.0, 80.0, 40.0), true, None);
        f.shared.ui.publish_presented_hits(1, hits.build());
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: true },
            pen_seen: false,
        });
        let ms = 1_000_000u64;
        let _ = f.send(RouterInput::ContactLeave { contact: 99, time_ns: 10 * ms });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(20 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(40 * ms) }],
        });
        let before: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(before, vec![PointerPhase::Down, PointerPhase::Up], "orphan ContactLeave must not activate ignore_fingers_on_controls before real pen use");

        let hover = content_input::Sample { position: [500.0, 300.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: 60 * ms, phase: PenPhase::Hover, estimate: None };
        let batch = test_batch_with(f.normalizers.entry(99).or_default(), 99, content_input::PressButton::Primary, BatchKind::Real, &[hover]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.send(RouterInput::ContactLeave { contact: 99, time_ns: 80 * ms });
        let _ = f.ui_rx.try_iter().count();
        let after_pen = 90 * ms;
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(after_pen) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Up, position_logical: Some([50.0, 40.0]), press_grant: None, time: InputTimestamp::same(after_pen + 20 * ms) }],
        });
        assert!(!f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { source: PointerSource::Touch { .. }, .. })),
            "real hover + leave on the same router must then activate ignore_fingers_on_controls");
    }

    #[test]
    fn a_replaced_touch_slot_ends_its_resting_palm() {
        let mut f = RouterFixture::new();
        f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
            size: crate::state::SurfaceSize::Logical([1400, 900]),
            scale: 1.0,
            ..Default::default()
        }));
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 1400.0, 900.0), true, None);
        f.shared.ui.publish_presented_hits(1, hits.build());
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let hover = content_input::Sample { position: [500.0, 400.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: 10 * ms, phase: PenPhase::Hover, estimate: None };
        let batch = test_batch_with(f.normalizers.entry(1).or_default(), 1, content_input::PressButton::Primary, BatchKind::Real, &[hover]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([620.0, 440.0]), press_grant: None, time: InputTimestamp::same(20 * ms) }],
        });
        let _ = f.send(RouterInput::ContactLeave { contact: 1, time_ns: 30 * ms });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([100.0, 100.0]), press_grant: None, time: InputTimestamp::same(100 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([100.0, 100.0]), press_grant: None, time: InputTimestamp::same(120 * ms) }],
        });
        let _ = f.ui_rx.try_iter().count();
        let after = 130 * ms;
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([620.0, 440.0]), press_grant: None, time: InputTimestamp::same(after) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Up, position_logical: Some([620.0, 440.0]), press_grant: None, time: InputTimestamp::same(after + 20 * ms) }],
        });
        let delivered: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(delivered, vec![PointerPhase::Down, PointerPhase::Up], "a tap in the old zone works once its palm is gone");
    }

    #[test]
    fn ignored_finger_allowed_target_tracks_compositor_scroll_without_rebuild_and_overlap_during_back() {
        let mut f = RouterFixture::new();
        f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
            size: crate::state::SurfaceSize::Logical([390, 844]),
            scale: 1.0,
            ..Default::default()
        }));
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: true },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let vp = Rect::new(0.0, 100.0, 200.0, 100.0);
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let scroll_tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::new([0.0, 0.0]),
            content_size: ctk_scene::Size::new(200.0, 300.0),
            viewport_size: ctk_scene::Size::new(200.0, 100.0),
            transform: scroll_tx,
        });
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(vp, true, None);
        let allowed_node = hits.push(Rect::new(20.0, 220.0, 160.0, 40.0), true, Some(scroll_id));
        hits.set_allow_finger(allowed_node, true);
        scene.hit_regions = hits.build().with_scroll_viewports(vec![(scroll_id, vp, [0.0, 0.0])]);
        let frame = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: vec![DirectScrollTarget {
                key: ScrollAreaKey(1),
                scroll_id,
                viewport_rect: vp,
                offset_y: 0.0,
                max_scroll_y: 200.0,
                axis: ctk::GestureAxis::Vertical,
            }],
            chrome_backdrop: None,
        };
        f.shared.ui.present_frame(&frame);

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([100.0, 140.0]), press_grant: None, time: InputTimestamp::same(10 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([100.0, 140.0]), press_grant: None, time: InputTimestamp::same(20 * ms) }],
        });
        assert!(f.ui_rx.try_iter().next().is_none(), "before scroll, allowed hit below viewport must not admit touch at [100, 140]");

        let mut scrolled_tree = frame.scene.scrolls.clone();
        let mut transforms = frame.scene.transforms.clone();
        scrolled_tree.scroll_by(scroll_id, [0.0, 100.0], &mut transforms);
        assert!(f.shared.ui.present_frame_sampled(&frame, &scrolled_tree, &transforms));
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([100.0, 140.0]), press_grant: None, time: InputTimestamp::same(40 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Up, position_logical: Some([100.0, 140.0]), press_grant: None, time: InputTimestamp::same(50 * ms) }],
        });
        let scrolled_phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Touch { .. }, presentation, .. } => {
                if let Some(p) = presentation { f.shared.ui.unpin_scene(p.scene_seq, 1); }
                Some(phase)
            }
            _ => None,
        }).collect();
        assert_eq!(scrolled_phases, vec![PointerPhase::Down, PointerPhase::Up],
            "compositor scroll without layout rebuild must move allowed target into [100, 140]");

        let mut overlap_scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let mut overlap_hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let lower_allowed = overlap_hits.push(Rect::new(300.0, 40.0, 64.0, 64.0), true, None);
        overlap_hits.set_allow_finger(lower_allowed, true);
        overlap_hits.push(Rect::new(300.0, 40.0, 64.0, 64.0), true, None);
        overlap_scene.hit_regions = overlap_hits.build();
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: Some(crate::state::EditorEdgeBack {
                insets: [0.0, 0.0],
                blocked: Vec::new(),
                policy: ctk::GesturePolicy::logical(1.0),
            }),
            platform: Arc::default(),
            scene_seq: 2,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: overlap_scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
        assert_eq!(f.shared.ui.presentation().1, 2, "no pin leaked from scene 1");
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Down, position_logical: Some([2.0, 400.0]), press_grant: None, time: InputTimestamp::same(100 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Move, position_logical: Some([30.0, 400.0]), press_grant: None, time: InputTimestamp::same(120 * ms) }],
        });
        let _ = f.ui_rx.try_iter().count();
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Down, position_logical: Some([332.0, 72.0]), press_grant: None, time: InputTimestamp::same(140 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Up, position_logical: Some([332.0, 72.0]), press_grant: None, time: InputTimestamp::same(150 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Move, position_logical: Some([120.0, 400.0]), press_grant: None, time: InputTimestamp::same(160 * ms) }],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Up, position_logical: Some([120.0, 400.0]), press_grant: None, time: InputTimestamp::same(180 * ms) }],
        });
        let mut saw_pointer = false;
        let mut back = Vec::new();
        for m in f.ui_rx.try_iter() {
            match m {
                ShellUiMsg::Pointer { .. } => saw_pointer = true,
                ShellUiMsg::BackGesture { phase, .. } => back.push(phase),
                _ => {}
            }
        }
        assert!(!saw_pointer, "blocked hit stacked above an allowed hit must be suppressed");
        assert!(back.contains(&BackGesturePhase::Committed), "blocked overlapping hit must not release or cancel active editor edge Back: {back:?}");
        f.shared.ui.publish_presented_hits(3, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 3, "blocked overlapping hit must not leak a presentation pin");
    }

    #[test]
    fn resting_in_zone_palm_on_exclusive_rail_does_not_block_real_finger_on_rail() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        f.shared.shell.layout.store(Arc::new(crate::state::ShellLayout {
            size: crate::state::SurfaceSize::Logical([1400, 900]),
            scale: 1.0,
            ..Default::default()
        }));
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let rail = hits.push(Rect::new(1320.0, 100.0, 80.0, 700.0), true, None);
        hits.set_exclusive_touch(rail);
        f.shared.ui.publish_presented_hits(1, hits.build());
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let hover = content_input::Sample {
            position: [1240.0, 420.0], pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
            time_ns: 10 * ms, phase: PenPhase::Hover, estimate: None,
        };
        let batch = test_batch_with(f.normalizers.entry(1).or_default(), 1, content_input::PressButton::Primary, BatchKind::Real, &[hover]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.ui_rx.try_iter().count();

        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        assert!(content(&f.send(touch(1, Down, [1360.0, 500.0], 20))).is_empty());
        assert!(f.ui_rx.try_recv().is_err(), "in-zone resting palm on brush rail must be suppressed and never capture ExclusiveUi");
        assert!(f.router.arbiter.is_touch_suppressed(1));

        assert!(content(&f.send(touch(2, Down, [1360.0, 160.0], 40))).is_empty());
        let finger_down = f.ui_rx.try_recv().expect("real finger on same brush rail must reach UI while palm rests in zone");
        assert!(matches!(finger_down, ShellUiMsg::Pointer { phase: Down, source: PointerSource::Touch { id: 2 }, .. }));
        if let ShellUiMsg::Pointer { presentation: Some(p), .. } = finger_down {
            f.shared.ui.unpin_scene(p.scene_seq, 1);
        }
        assert!(content(&f.send(touch(2, Move, [1360.0, 200.0], 60))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Move, source: PointerSource::Touch { id: 2 }, .. })));

        assert!(content(&f.send(touch(3, Down, [400.0, 400.0], 80))).is_empty(),
            "extra canvas finger while real finger holds exclusive rail must be swallowed");
        assert!(f.ui_rx.try_recv().is_err());
        assert!(!f.router.arbiter.is_touch_suppressed(3), "Swallowed stays separate from palm suppression");

        assert!(content(&f.send(touch(2, Up, [1360.0, 200.0], 100))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Up, source: PointerSource::Touch { id: 2 }, .. })));
        let _ = f.send(touch(3, Up, [400.0, 400.0], 110));
        let _ = f.send(touch(1, Up, [1360.0, 500.0], 120));
        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 2, "neither suppressed palm nor swallowed touch may leak a pin");

        let mut hits2 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let rail2 = hits2.push(Rect::new(1320.0, 100.0, 80.0, 700.0), true, None);
        hits2.set_exclusive_touch(rail2);
        f.shared.ui.publish_presented_hits(3, hits2.build());
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: true },
            pen_seen: true,
        });
        let _ = f.send(RouterInput::ContactLeave { contact: 1, time_ns: 130 * ms });
        let after_pen = 140;
        assert!(content(&f.send(touch(4, Down, [1360.0, 160.0], after_pen))).is_empty());
        assert!(f.ui_rx.try_recv().is_err(), "palm-ignored touch on rail must not capture ExclusiveUi");
        let canvas_after = content(&f.send(touch(5, Down, [400.0, 400.0], after_pen + 20)));
        assert!(matches!(canvas_after.as_slice(), [ContentTouch { phase: Down, .. }]),
            "canvas touch must not be swallowed after a palm-ignored press on an exclusive rail");
        let _ = f.send(touch(4, Up, [1360.0, 160.0], after_pen + 30));
        let _ = f.send(touch(5, Up, [400.0, 400.0], after_pen + 40));
        f.shared.ui.publish_presented_hits(4, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 4);
    }

    #[test]
    fn swallowed_rail_contact_keeps_counting_toward_single_finger_edge_back() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let viewport = [390.0, 844.0];
        let cfg = crate::state::EditorEdgeBack { insets: [0.0, 0.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) };
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(viewport[0], viewport[1]), 1.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let rail = hits.push(Rect::new(340.0, 200.0, 50.0, 200.0), true, None);
        hits.set_exclusive_touch(rail);
        scene.hit_regions = hits.build();
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: Some(cfg),
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        assert!(content(&f.send(touch(1, Down, [360.0, 300.0], 10))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Down, .. })));
        assert!(content(&f.send(touch(2, Down, [200.0, 400.0], 30))).is_empty(), "B on canvas while rail A is held must be swallowed");
        assert!(f.ui_rx.try_recv().is_err());
        assert!(content(&f.send(touch(1, Up, [360.0, 300.0], 50))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Up, .. })));

        let c_down = content(&f.send(touch(3, Down, [4.0, 400.0], 70)));
        assert_eq!(
            c_down.iter().map(|c| (c.phase, c.position_physical[0])).collect::<Vec<_>>(),
            vec![(Down, 4.0)],
            "C on free edge while swallowed B remains down must go directly to content without arming Back",
        );
        let c_m1 = content(&f.send(touch(3, Move, [24.0, 400.0], 90)));
        let c_m2 = content(&f.send(touch(3, Move, [120.0, 400.0], 110)));
        let c_up = content(&f.send(touch(3, Up, [120.0, 400.0], 130)));
        assert_eq!(c_m1.len(), 1);
        assert_eq!(c_m2.len(), 1);
        assert_eq!(c_up.len(), 1);
        assert!(back_gestures(&f.ui_rx).is_empty(), "C swipe while swallowed B remains down must emit no Back");

        assert!(content(&f.send(touch(2, Up, [200.0, 400.0], 150))).is_empty(), "swallowed B lift must remain undelivered");
        assert!(f.ui_rx.try_recv().is_err());

        assert!(content(&f.send(touch(4, Down, [4.0, 400.0], 170))).is_empty());
        assert!(content(&f.send(touch(4, Move, [24.0, 400.0], 190))).is_empty());
        assert!(content(&f.send(touch(4, Move, [120.0, 400.0], 210))).is_empty());
        assert!(content(&f.send(touch(4, Up, [120.0, 400.0], 230))).is_empty());
        let phases = back_gestures(&f.ui_rx);
        assert_eq!(phases.first(), Some(&BackGesturePhase::Started));
        assert_eq!(phases.last(), Some(&BackGesturePhase::Committed), "Back must work normally after swallowed B lifts");
    }

    #[test]
    fn pen_hover_cancels_in_zone_touches_and_preserves_outside_and_reentry_rechecks() {
        let mut f = RouterFixture::new();
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], kind: BatchKind, t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 }, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, kind, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };

        let in_zone_pos = [780.0, 500.0];
        let outside_pos = [420.0, 300.0];
        let d1 = content(&f.send(touch(1, PointerPhase::Down, in_zone_pos, 10)));
        let d2 = content(&f.send(touch(2, PointerPhase::Down, outside_pos, 12)));
        assert_eq!(d1.len(), 1);
        assert_eq!(d2.len(), 1);
        let id1 = d1[0].id;
        let id2 = d2[0].id;

        let mut synth = ContactNormalizer::new();
        let _ = test_batch_with(&mut synth, 7, content_input::PressButton::Primary, BatchKind::Real, &[
            content_input::Sample { position: [700.0, 450.0], pressure: 0.5, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: 14 * ms, phase: PenPhase::Down, estimate: None },
        ]);
        let pred_batch = test_batch_with(&mut synth, 7, content_input::PressButton::Primary, BatchKind::Predicted, &[
            content_input::Sample { position: [700.0, 450.0], pressure: 0.5, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: 15 * ms, phase: PenPhase::Move, estimate: None },
        ]);
        let pred = content(&f.send(RouterInput::Contact(ContactInput { batch: pred_batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None })));
        assert!(pred.is_empty(), "predicted contact must not establish arrival or cancel touches");
        let corr_batch = test_batch_with(&mut synth, 7, content_input::PressButton::Primary, BatchKind::Correction, &[
            content_input::Sample {
                position: [700.0, 450.0], pressure: 0.5, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: 16 * ms,
                phase: PenPhase::Move, estimate: Some(content_input::Estimate { token: std::num::NonZeroU64::new(1).unwrap(), more_expected: false }),
            },
        ]);
        let corr = content(&f.send(RouterInput::Contact(ContactInput { batch: corr_batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None })));
        assert!(corr.is_empty(), "correction contact must not establish arrival or cancel touches");

        let hover1 = content(&send_pen(&mut f, PenPhase::Hover, [700.0, 450.0], BatchKind::Real, 20));
        assert_eq!(hover1.len(), 1, "first real hover must cancel only in-zone contact: {hover1:?}");
        assert_eq!((hover1[0].id, hover1[0].phase, hover1[0].cancel_reason), (id1, PointerPhase::Cancel, TouchCancelReason::Rollback));

        let late_move1 = content(&f.send(touch(1, PointerPhase::Move, [790.0, 510.0], 25)));
        assert!(late_move1.is_empty(), "cancelled palm slot must remain suppressed until physical terminal");

        let hover_move = content(&send_pen(&mut f, PenPhase::Hover, [360.0, 260.0], BatchKind::Real, 30));
        assert!(hover_move.is_empty(), "subsequent hover Move must not sweep fingers across the screen");

        let out_move = content(&f.send(touch(2, PointerPhase::Move, [460.0, 320.0], 35)));
        assert_eq!(out_move.len(), 1, "out-of-zone finger must continue smoothly across hover Move");
        assert_eq!((out_move[0].id, out_move[0].phase), (id2, PointerPhase::Move));

        let _ = f.send(RouterInput::ContactLeave { contact: 7, time_ns: 40 * ms });
        let reentry = content(&send_pen(&mut f, PenPhase::Hover, [400.0, 280.0], BatchKind::Real, 100));
        assert_eq!(reentry.len(), 1, "hover re-entry must re-evaluate at the new pose and cancel newly in-zone finger: {reentry:?}");
        assert_eq!((reentry[0].id, reentry[0].phase, reentry[0].cancel_reason), (id2, PointerPhase::Cancel, TouchCancelReason::Rollback));

        let _ = f.send(touch(1, PointerPhase::Up, [790.0, 510.0], 120));
        let _ = f.send(touch(2, PointerPhase::Up, [460.0, 320.0], 125));
    }

    #[test]
    fn moving_two_finger_pair_survives_pen_hover_and_ends_with_keep_view_on_pen_down_or_platform_cancel() {
        let ms = 1_000_000u64;
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 }, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let touch_one = |slot, phase, pos, t_ms| TouchInput {
            slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms),
        };
        let setup_router = || {
            let f = RouterFixture::new();
            f.shared.ui.set_palm(crate::state::PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            f
        };

        let mut f = setup_router();
        let d = content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [660.0, 480.0], 10),
            touch_one(2, PointerPhase::Down, [760.0, 520.0], 12),
        ] }));
        let (id1, id2) = (d[0].id, d[1].id);
        let _ = content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [640.0, 460.0], 20),
            touch_one(2, PointerPhase::Move, [790.0, 540.0], 22),
        ] }));
        assert!(content(&send_pen(&mut f, PenPhase::Hover, [600.0, 450.0], 30)).is_empty(),
            "hover entry leaves a moving pair inside the palm zone untouched");
        let after_hover = content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [620.0, 440.0], 40),
            touch_one(2, PointerPhase::Move, [810.0, 560.0], 42),
        ] }));
        assert_eq!(after_hover.len(), 2, "both pair contacts continue moving during hover");
        let down_cancel = content(&send_pen(&mut f, PenPhase::Down, [600.0, 450.0], 50));
        assert_eq!(down_cancel.len(), 2);
        assert!(down_cancel.iter().all(|c| c.phase == PointerPhase::Cancel && c.cancel_reason == TouchCancelReason::KeepView),
            "pen down ends a moving pair inside the palm zone with KeepView: {down_cancel:?}");
        assert!(down_cancel.iter().any(|c| c.id == id1) && down_cancel.iter().any(|c| c.id == id2));

        let mut both = setup_router();
        let _ = content(&both.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [300.0, 300.0], 10),
            touch_one(2, PointerPhase::Down, [500.0, 300.0], 12),
        ] }));
        let _ = content(&both.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [280.0, 300.0], 20),
            touch_one(2, PointerPhase::Move, [520.0, 300.0], 22),
        ] }));
        let cancel_both = content(&both.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Cancel, [280.0, 300.0], 30),
            touch_one(2, PointerPhase::Cancel, [520.0, 300.0], 30),
        ] }));
        assert_eq!(cancel_both.len(), 2);
        assert!(cancel_both.iter().all(|c| c.cancel_reason == TouchCancelReason::KeepView));

        let mut seq = setup_router();
        let _ = content(&seq.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [300.0, 300.0], 10),
            touch_one(2, PointerPhase::Down, [500.0, 300.0], 12),
        ] }));
        let _ = content(&seq.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [300.0, 330.0], 20),
            touch_one(2, PointerPhase::Move, [500.0, 270.0], 22),
        ] }));
        let c1 = content(&seq.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch_one(1, PointerPhase::Cancel, [300.0, 330.0], 30)] }));
        let c2 = content(&seq.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch_one(2, PointerPhase::Cancel, [500.0, 270.0], 35)] }));
        assert_eq!((c1[0].cancel_reason, c2[0].cancel_reason), (TouchCancelReason::KeepView, TouchCancelReason::KeepView),
            "sequential platform cancels of a rotating pair both end with KeepView");

        let mut all = setup_router();
        let _ = content(&all.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [300.0, 300.0], 10),
            touch_one(2, PointerPhase::Down, [500.0, 300.0], 12),
        ] }));
        let _ = content(&all.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [320.0, 300.0], 20),
            touch_one(2, PointerPhase::Move, [520.0, 300.0], 22),
        ] }));
        let cancel_all = content(&all.send(RouterInput::TouchCancelAll { scale: 1.0, time: InputTimestamp::same(30 * ms) }));
        assert_eq!(cancel_all.len(), 2);
        assert!(cancel_all.iter().all(|c| c.cancel_reason == TouchCancelReason::KeepView));

        let mut three = setup_router();
        let _ = content(&three.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [660.0, 480.0], 10),
            touch_one(2, PointerPhase::Down, [720.0, 500.0], 11),
            touch_one(3, PointerPhase::Down, [780.0, 520.0], 12),
        ] }));
        let _ = content(&three.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch_one(3, PointerPhase::Up, [780.0, 520.0], 15)] }));
        let _ = content(&three.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [630.0, 460.0], 20),
            touch_one(2, PointerPhase::Move, [750.0, 520.0], 22),
        ] }));
        let three_hover = content(&send_pen(&mut three, PenPhase::Hover, [600.0, 450.0], 30));
        assert_eq!(three_hover.len(), 2);
        assert!(three_hover.iter().all(|c| c.cancel_reason == TouchCancelReason::Rollback),
            "a gesture that began with three fingers is never a pair");

        let mut resting = setup_router();
        let _ = content(&resting.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Down, [660.0, 480.0], 10),
            touch_one(2, PointerPhase::Down, [720.0, 500.0], 12),
        ] }));
        let _ = content(&resting.send(RouterInput::Touch { scale: 1.0, contacts: vec![
            touch_one(1, PointerPhase::Move, [663.0, 481.0], 20),
            touch_one(2, PointerPhase::Move, [723.0, 501.0], 22),
        ] }));
        let rest_hover = content(&send_pen(&mut resting, PenPhase::Hover, [600.0, 450.0], 30));
        assert_eq!(rest_hover.len(), 2);
        assert!(rest_hover.iter().all(|c| c.cancel_reason == TouchCancelReason::Rollback),
            "two resting palm contacts that never moved past slop still roll back");
    }

    #[test]
    fn pen_arrival_cancels_in_zone_edge_back_preserves_outside_candidate_and_routes_down_reasons() {
        use crate::state::{EditorEdgeBack, PresentedPalm};
        #[derive(Debug)]
        struct Band;
        impl ctk::pointer::ContentGestureRegion for Band {
            fn content_revision(&self, p: [f32; 2]) -> Option<u64> {
                ((350.0..=470.0).contains(&p[0]) && (200.0..=320.0).contains(&p[1])).then_some(77)
            }
        }
        let ms = 1_000_000u64;
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], tilt: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 }, tilt, twist: 0.0, distance: 0.2,
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        for claimed in [false, true] {
            let mut f = RouterFixture::new();
            f.shared.ui.set_hit_regions(HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
            let mut hits = (*f.shared.ui.presented_hits.load_full()).clone();
            hits.viewport = Some(ctk_scene::Size::new(1200.0, 800.0));
            hits.editor_edge_back = Some(EditorEdgeBack { insets: [24.0, 24.0], blocked: Vec::new(), policy: ctk::GesturePolicy::logical(1.0) });
            f.shared.ui.presented_hits.store(Arc::new(hits));
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            assert!(content(&f.send(touch(1, PointerPhase::Down, [1192.0, 500.0], 10))).is_empty());
            if claimed {
                assert!(content(&f.send(touch(1, PointerPhase::Move, [1160.0, 500.0], 20))).is_empty());
                let _ = f.ui_rx.try_iter().count();
            }
            let hover_content = content(&send_pen(&mut f, PenPhase::Hover, [1100.0, 450.0], [0.35, 0.0], 30));
            assert!(hover_content.is_empty(), "in-zone EdgeBack cancel must not emit content touch");
            let ui_msgs: Vec<_> = f.ui_rx.try_iter().collect();
            assert_eq!(
                ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::BackGesture { phase: BackGesturePhase::Cancelled, .. })),
                claimed,
                "claimed={claimed}: BackGesturePhase::Cancelled must fire iff EdgeBack was claimed"
            );
            assert!(content(&f.send(touch(1, PointerPhase::Move, [1120.0, 500.0], 40))).is_empty(),
                "suppressed EdgeBack slot must never return its original Down to content");
            assert!(content(&f.send(touch(1, PointerPhase::Up, [1120.0, 500.0], 50))).is_empty());
        }

        for ignored in [false, true] {
            let mut f = RouterFixture::new();
            let mut hits = (*f.shared.ui.presented_hits.load_full()).clone();
            hits.content_gesture = Some(Arc::new(Band));
            f.shared.ui.presented_hits.store(Arc::new(hits));
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: ignored },
                pen_seen: true,
            });
            let down = content(&f.send(touch(1, PointerPhase::Down, [400.0, 260.0], 10)));
            let expected = if ignored { ContactRoute::Direct } else { ContactRoute::SingleGesture(77) };
            assert_eq!(down[0].route, expected, "a finger ignored on panels is never offered a panel edge");
        }

        let mut solo = RouterFixture::new();
        let mut solo_hits = (*solo.shared.ui.presented_hits.load_full()).clone();
        solo_hits.content_gesture = Some(Arc::new(Band));
        solo.shared.ui.presented_hits.store(Arc::new(solo_hits));
        solo.shared.ui.set_palm(PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let s1 = content(&solo.send(touch(1, PointerPhase::Down, [400.0, 260.0], 10)));
        assert_eq!(s1[0].route, ContactRoute::SingleGesture(77));
        assert!(content(&send_pen(&mut solo, PenPhase::Hover, [700.0, 450.0], [0.35, 0.0], 20)).is_empty());
        let s_move = content(&solo.send(touch(1, PointerPhase::Move, [410.0, 265.0], 25)));
        assert_eq!(s_move[0].route, ContactRoute::SingleGesture(77), "out-of-zone admitted content_touch_candidate must survive hover");
        let _ = solo.send(touch(1, PointerPhase::Up, [410.0, 265.0], 30));

        let mut f = RouterFixture::new();
        f.shared.ui.set_palm(PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let c1 = content(&f.send(touch(1, PointerPhase::Down, [400.0, 260.0], 10)));
        let c2 = content(&f.send(touch(2, PointerPhase::Down, [780.0, 500.0], 12)));
        let (id1, id2) = (c1[0].id, c2[0].id);
        let _ = f.send(touch(3, PointerPhase::Down, [40.0, 40.0], 14));
        let _ = f.ui_rx.try_iter().count();

        let hover_cancel = content(&send_pen(&mut f, PenPhase::Hover, [700.0, 450.0], [0.35, 0.0], 20));
        assert_eq!(hover_cancel.len(), 1);
        assert_eq!((hover_cancel[0].id, hover_cancel[0].phase, hover_cancel[0].cancel_reason), (id2, PointerPhase::Cancel, TouchCancelReason::Rollback));

        let down_cancel = content(&send_pen(&mut f, PenPhase::Down, [700.0, 450.0], [0.35, 0.0], 30));
        assert_eq!(down_cancel.len(), 1);
        assert_eq!((down_cancel[0].id, down_cancel[0].phase, down_cancel[0].cancel_reason), (id1, PointerPhase::Cancel, TouchCancelReason::KeepView));
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { .. }, .. })),
            "active UI touch must receive Cancel on pen Down");
        let _ = send_pen(&mut f, PenPhase::Up, [700.0, 450.0], [0.35, 0.0], 40);
        let _ = f.send(touch(1, PointerPhase::Up, [410.0, 265.0], 50));
        let _ = f.send(touch(2, PointerPhase::Up, [780.0, 500.0], 52));
        let _ = f.send(touch(3, PointerPhase::Up, [40.0, 40.0], 54));

        let r1 = content(&f.send(touch(5, PointerPhase::Down, [500.0, 400.0], 2_000)));
        let r2 = content(&f.send(touch(5, PointerPhase::Down, [520.0, 410.0], 2_020)));
        assert_eq!(r2.len(), 2);
        assert_eq!((r2[0].id, r2[0].phase, r2[0].cancel_reason), (r1[0].id, PointerPhase::Cancel, TouchCancelReason::Rollback));
        assert_eq!(r2[1].phase, PointerPhase::Down);
        assert_ne!(r2[1].id, r1[0].id);
    }

    #[test]
    fn lifecycle_retires_a_buffered_palm_lift() {
        let mut f = RouterFixture::new();
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let ms = 1_000_000u64;
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_hover = |f: &mut RouterFixture, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2,
                time_ns: t_ms * ms, phase: PenPhase::Hover, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };

        assert_eq!(content(&f.send(touch(1, PointerPhase::Down, [780.0, 500.0], 10))).len(), 1);
        let live = content(&f.send(touch(4, PointerPhase::Down, [400.0, 260.0], 12)));
        assert_eq!(live.len(), 1);
        assert_eq!(content(&send_hover(&mut f, [700.0, 450.0], 20)).len(), 1);
        let _ = f.send(RouterInput::ContactLeave { contact: 7, time_ns: 30 * ms });
        let _ = f.send(RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([780.0, 500.0]), press_grant: None, time: InputTimestamp::same(500 * ms) },
        });
        let _ = f.send(RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot: 4, phase: PointerPhase::Up, position_logical: Some([400.0, 260.0]), press_grant: None, time: InputTimestamp::same(520 * ms) },
        });
        let inactive = content(&f.send(RouterInput::Lifecycle { state: Lifecycle::Inactive, scale: 1.0, time: InputTimestamp::same(900 * ms) }));
        assert_eq!(inactive.len(), 1, "live content touch with buffered Up must still receive Cancel on lifecycle end");
        assert_eq!((inactive[0].id, inactive[0].phase), (live[0].id, PointerPhase::Cancel));
        let _ = f.send(RouterInput::Lifecycle { state: Lifecycle::Active, scale: 1.0, time: InputTimestamp::same(1_000 * ms) });

        assert_eq!(content(&f.send(touch(2, PointerPhase::Down, [780.0, 500.0], 1_100))).len(), 1);
        let _ = f.send(touch(2, PointerPhase::Up, [780.0, 500.0], 1_120));
    }


    #[test]
    fn pending_edge_winning_strip_drag_emits_zero_content_phases_and_releases_pin() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let sheet = Rect::new(0.0, 420.0, 390.0, 424.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        scene.hit_regions = hits.build()
            .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                revision: 7,
                sheet_rect: sheet,
                axis: 1,
                closing_sign: 1.0,
                reach: 36.0,
                closing_only: true,
                grip_binding: 42,
                touch_slop: 8.0,
                hold_ns: 450 * ms,
                exclusions: None,
            }))
            .with_surfaces(test_surface(3, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 1,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        });
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        assert!(content(&f.send(touch(0, Down, [120.0, 404.0], 10))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        assert!(content(&f.send(touch(0, Move, [120.0, 409.0], 20))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        assert!(content(&f.send(touch(0, Move, [120.0, 422.0], 30))).is_empty());
        let claim = f.ui_rx.try_recv().expect("winning strip drag emits EdgeClaimBegin");
        match claim {
            ShellUiMsg::EdgeClaimBegin { claim, presentation } => {
                assert_eq!(claim.source, PointerSource::Touch { id: 1 });
                assert_eq!(claim.axis, ctk::GestureAxis::Vertical);
                assert_eq!(claim.revision, 7);
                assert_eq!(claim.grip_binding, 42);
                assert_eq!(claim.down_pos, [120.0, 404.0]);
                assert_eq!(claim.down_ns, 10 * ms);
                assert_eq!(claim.pos, [120.0, 422.0]);
                assert_eq!(claim.input_ns, 30 * ms);
                f.shared.ui.unpin_scene(presentation.scene_seq, 1);
            }
            _ => panic!("expected EdgeClaimBegin"),
        }

        assert!(content(&f.send(touch(0, Move, [120.0, 500.0], 40))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Move, position_logical: [120.0, 500.0], .. })));
        assert!(content(&f.send(touch(0, Up, [120.0, 520.0], 50))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Up, position_logical: [120.0, 520.0], .. })));
        assert!(f.ui_rx.try_recv().is_err());

        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 2);
    }

    #[test]
    fn pending_edge_replay_flick_cancel_pen_takeover_opening_and_exclusions() {
        use PointerPhase::{Cancel, Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 420.0, 390.0, 424.0);
        let present = |f: &RouterFixture, seq: u64, closing_only: bool, with_dismissal: bool, exclusions: Vec<Rect>| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: seq,
                    sheet_rect: sheet,
                    axis: 1,
                    closing_sign: 1.0,
                    reach: 36.0,
                    closing_only,
                    grip_binding: 99,
                    touch_slop: 8.0,
                    hold_ns: 450 * ms,
                    exclusions: (!exclusions.is_empty()).then(|| {
                        #[derive(Debug)]
                        struct RectExclusions(Vec<Rect>);
                        impl ctk_scene::PointHitTest for RectExclusions {
                            fn contains(&self, point: [f32; 2]) -> bool {
                                self.0.iter().any(|r| r.contains(point))
                            }
                        }
                        ctk_scene::SharedHitTest::new(RectExclusions(exclusions))
                    }),
                }))
                .with_surfaces(
                    if with_dismissal { test_surface(seq, ctk_scene::SurfacePreset::BlocksMouseAndFinger) } else { Arc::default() },
                    8.0,
                );
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None,
                editor_edge_back: None,
                platform: Arc::default(),
                scene_seq: seq,
                configure_generation: 1,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                scene,
                direct_scroll_targets: Vec::new(),
                chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        present(&f, 1, true, false, Vec::new());
        assert!(content(&f.send(touch(0, Down, [120.0, 404.0], 10))).is_empty());
        assert!(content(&f.send(touch(0, Move, [122.0, 401.0], 20))).is_empty());
        let replayed = content(&f.send(touch(0, Move, [120.0, 388.0], 30)));
        assert_eq!(
            replayed.iter().map(|c| (c.phase, c.position_physical, c.time.event_ns)).collect::<Vec<_>>(),
            vec![
                (Down, [120.0, 404.0], 10 * ms),
                (Move, [122.0, 401.0], 20 * ms),
                (Move, [120.0, 388.0], 30 * ms),
            ],
        );
        let _ = f.send(touch(0, Up, [120.0, 388.0], 40));

        present(&f, 2, true, true, Vec::new());
        assert!(content(&f.send(touch(1, Down, [120.0, 404.0], 100))).is_empty());
        assert!(content(&f.send(touch(1, Up, [120.0, 424.0], 115))).is_empty());
        match f.ui_rx.try_recv().expect("up-only flick claims edge") {
            ShellUiMsg::EdgeClaimBegin { presentation, .. } => f.shared.ui.unpin_scene(presentation.scene_seq, 1),
            _ => panic!("expected EdgeClaimBegin"),
        }
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::Pointer { phase: Up, .. })));

        present(&f, 3, false, true, Vec::new());
        assert!(content(&f.send(touch(2, Down, [120.0, 404.0], 200))).is_empty());
        assert!(content(&f.send(touch(2, Move, [120.0, 386.0], 215))).is_empty());
        match f.ui_rx.try_recv().expect("closing_only=false accepts opening drag") {
            ShellUiMsg::EdgeClaimBegin { presentation, .. } => f.shared.ui.unpin_scene(presentation.scene_seq, 1),
            _ => panic!("expected EdgeClaimBegin"),
        }
        let _ = f.send(touch(2, Up, [120.0, 386.0], 230));
        let _ = f.ui_rx.try_iter().count();

        present(&f, 4, true, true, Vec::new());
        assert!(content(&f.send(touch(3, Down, [120.0, 404.0], 300))).is_empty());
        assert!(content(&f.send(touch(3, Cancel, [120.0, 404.0], 310))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        present(&f, 5, true, true, Vec::new());
        assert!(content(&f.send(touch(4, Down, [120.0, 404.0], 400))).is_empty());
        let pen_down = content_input::Sample {
            position: [120.0, 200.0], pressure: 0.7, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: 410 * ms, phase: PenPhase::Down, estimate: None,
        };
        let batch = test_batch_with(f.normalizers.entry(1).or_default(), 1, content_input::PressButton::Primary, BatchKind::Real, &[pen_down]);
        let pen_actions = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(content(&pen_actions).is_empty());
        assert!(pen_actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(f.ui_rx.try_recv().is_err());
        let pen_up = content_input::Sample {
            position: [120.0, 200.0], pressure: 0.0, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: 420 * ms, phase: PenPhase::Up, estimate: None,
        };
        let batch = test_batch_with(f.normalizers.entry(1).or_default(), 1, content_input::PressButton::Primary, BatchKind::Real, &[pen_up]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(5)]));
        let _ = f.send(RouterInput::ContactLeave { contact: 1, time_ns: 430 * ms });
        let _ = f.send(touch(4, Up, [120.0, 404.0], 440));
        let _ = f.ui_rx.try_iter().count();

        present(&f, 6, true, false, vec![Rect::new(100.0, 390.0, 40.0, 30.0)]);
        let excluded = content(&f.send(touch(5, Down, [120.0, 404.0], 2_000)));
        assert_eq!(excluded.len(), 1);
        assert_eq!(excluded[0].phase, Down);
        let _ = f.send(touch(5, Up, [120.0, 404.0], 2_020));

        f.shared.ui.publish_presented_hits(7, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 7);
    }

    #[test]
    fn pending_dismiss_and_edge_chord_handoff_within_vs_after_window() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 420.0, 390.0, 424.0);
        let present = |f: &RouterFixture, seq: u64| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: seq,
                    sheet_rect: sheet,
                    axis: 1,
                    closing_sign: 1.0,
                    reach: 36.0,
                    closing_only: true,
                    grip_binding: 55,
                    touch_slop: 8.0,
                    hold_ns: 450 * ms,
                    exclusions: None,
                }))
                .with_surfaces(test_surface(seq, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None,
                editor_edge_back: None,
                platform: Arc::default(),
                scene_seq: seq,
                configure_generation: 1,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                scene,
                direct_scroll_targets: Vec::new(),
                chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        present(&f, 1);
        assert!(content(&f.send(touch(0, Down, [120.0, 200.0], 10))).is_empty());
        let chord = content(&f.send(touch(1, Down, [220.0, 200.0], 90)));
        assert_eq!(chord.len(), 2);
        assert!(chord.iter().all(|c| c.navigation_only && c.phase == Down));
        assert_eq!(chord[0].time.event_ns, 10 * ms);
        assert_eq!(chord[1].time.event_ns, 90 * ms);
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(0, Up, [120.0, 200.0], 110));
        let _ = f.send(touch(1, Up, [220.0, 200.0], 115));

        present(&f, 2);
        assert!(content(&f.send(touch(2, Down, [120.0, 404.0], 200))).is_empty());
        let edge_chord = content(&f.send(touch(3, Down, [220.0, 200.0], 280)));
        assert_eq!(edge_chord.len(), 2);
        assert!(edge_chord.iter().all(|c| c.navigation_only && c.phase == Down));
        assert_eq!(edge_chord[0].time.event_ns, 200 * ms);
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(2, Up, [120.0, 404.0], 300));
        let _ = f.send(touch(3, Up, [220.0, 200.0], 305));

        present(&f, 3);
        assert!(content(&f.send(touch(4, Down, [120.0, 200.0], 400))).is_empty());
        let late = content(&f.send(touch(5, Down, [220.0, 200.0], 1_000)));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(late.is_empty());
        let _ = f.send(touch(4, Up, [120.0, 200.0], 1_020));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(3)]));
        let _ = f.send(touch(5, Up, [220.0, 200.0], 1_030));
        assert!(f.ui_rx.try_recv().is_err());

        present(&f, 4);
        assert!(content(&f.send(touch(6, Down, [120.0, 200.0], 1_100))).is_empty());
        assert!(content(&f.send(touch(6, Move, [120.0, 220.0], 1_120))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(content(&f.send(touch(6, Up, [120.0, 220.0], 1_140))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(4)]));
        assert!(f.ui_rx.try_recv().is_err());

        present(&f, 5);
        assert!(content(&f.send(touch(7, Down, [120.0, 404.0], 1_200))).is_empty());
        assert!(content(&f.send(touch(7, Up, [120.0, 404.0], 1_220))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(5)]));

        f.shared.ui.publish_presented_hits(6, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 6);
    }

    #[test]
    fn press_order_palm_exclusive_menu_transient_ui_mouse_and_pen() {
        use PointerPhase::{Down, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 420.0, 390.0, 424.0);
        let tile = Rect::new(10.0, 10.0, 48.0, 48.0);
        let rail = Rect::new(340.0, 100.0, 50.0, 200.0);
        let present = |f: &RouterFixture, seq: u64, with_menu: bool, with_transient: bool| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            let _ = hits.push(tile, true, None);
            let rail_idx = hits.push(rail, true, None);
            hits.set_exclusive_touch(rail_idx);
            let mut surfaces = vec![ctk_scene::SurfaceEntry::new(
                ctk_scene::SurfaceId::session(seq),
                ctk_scene::SurfacePreset::BlocksMouseAndFinger,
            )];
            if with_transient {
                let pop = hits.push(Rect::new(200.0, 50.0, 120.0, 120.0), true, None);
                let pop_id = ctk_scene::SurfaceId::popover(seq);
                hits.set_surface(pop, Some(pop_id));
                surfaces.push(ctk_scene::SurfaceEntry::new(pop_id, ctk_scene::SurfacePreset::POPUP_MODAL));
            }
            if with_menu {
                surfaces.push(test_menu_surface(seq, None));
            }
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: seq,
                    sheet_rect: sheet,
                    axis: 1,
                    closing_sign: 1.0,
                    reach: 36.0,
                    closing_only: true,
                    grip_binding: 77,
                    touch_slop: 8.0,
                    hold_ns: 450 * ms,
                    exclusions: None,
                }))
                .with_surfaces(Arc::from(surfaces), 8.0);
            if with_menu {
                scene.hit_regions.4 = Some(ctk_scene::PresentedMenu {
                    generation: seq,
                    panes: Arc::from([ctk_scene::PresentedMenuPane {
                        id: 1,
                        rows_id: 1,
                        outline: ctk_scene::PopupOutline::rectangular(Rect::new(200.0, 50.0, 120.0, 120.0)),
                        rows: Arc::from([]),
                    }]),
                });
            }
            f.shared.ui.set_live_surfaces(scene.hit_regions.surfaces().iter().map(|s| s.id).collect());
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None,
                editor_edge_back: None,
                platform: Arc::default(),
                scene_seq: seq,
                configure_generation: 1,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                scene,
                direct_scroll_targets: Vec::new(),
                chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        present(&f, 1, true, false);
        assert!(content(&f.send(touch(0, Down, [120.0, 404.0], 10))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(0, Up, [120.0, 404.0], 20));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::menu(1)]));
        assert!(f.ui_rx.try_recv().is_err());

        present(&f, 2, false, true);
        assert!(content(&f.send(touch(1, Down, [120.0, 404.0], 30))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(1, Up, [120.0, 404.0], 40));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::popover(2)]));
        assert!(f.ui_rx.try_recv().is_err());

        present(&f, 3, false, false);
        assert!(content(&f.send(touch(2, Down, [30.0, 30.0], 50))).is_empty());
        match f.ui_rx.try_recv().expect("opaque UI tile receives pointer directly") {
            ShellUiMsg::Pointer { phase: Down, presentation: Some(p), .. } => f.shared.ui.unpin_scene(p.scene_seq, 1),
            _ => panic!("expected Pointer Down on opaque tile"),
        }
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(2, Up, [30.0, 30.0], 60));
        let _ = f.ui_rx.try_iter().count();

        present(&f, 4, false, false);
        assert!(content(&f.send(touch(3, Down, [360.0, 150.0], 70))).is_empty());
        if let Ok(ShellUiMsg::Pointer { presentation: Some(p), .. }) = f.ui_rx.try_recv() {
            f.shared.ui.unpin_scene(p.scene_seq, 1);
        }
        assert!(content(&f.send(touch(4, Down, [120.0, 200.0], 80))).is_empty());
        let _ = f.send(touch(3, Up, [360.0, 150.0], 90));
        let _ = f.ui_rx.try_iter().count();
        assert!(content(&f.send(touch(5, Down, [120.0, 404.0], 100))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        let _ = f.send(touch(4, Up, [120.0, 200.0], 110));
        let _ = f.send(touch(5, Up, [120.0, 404.0], 120));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(4)]));

        present(&f, 5, false, false);
        let _ = f.send(RouterInput::PointerMove {
            buttons: None, position_logical: [120.0, 200.0], scale: 1.0,
            modifiers: KeyModifiers::default(), time: InputTimestamp::same(130 * ms),
        });
        let mouse_down = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(140 * ms),
        });
        assert!(!mouse_down.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(5)]));
        let _ = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: false, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(150 * ms),
        });

        present(&f, 6, false, false);
        let pen_down = content_input::Sample {
            position: [120.0, 200.0], pressure: 0.7, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: 160 * ms, phase: PenPhase::Down, estimate: None,
        };
        let batch = test_batch_with(f.normalizers.entry(2).or_default(), 2, content_input::PressButton::Primary, BatchKind::Real, &[pen_down]);
        let pen_actions = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(pen_actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(f.ui_rx.try_recv().is_err());
        let pen_up = content_input::Sample {
            position: [120.0, 200.0], pressure: 0.0, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: 170 * ms, phase: PenPhase::Up, estimate: None,
        };
        let batch = test_batch_with(f.normalizers.entry(2).or_default(), 2, content_input::PressButton::Primary, BatchKind::Real, &[pen_up]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(6)]));

        f.shared.ui.publish_presented_hits(7, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 7);
    }

    #[test]
    fn routing_r2_content_dismissal_deduplicates_once_and_keeps_policy_until_redraw() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        scene.hit_regions = hits.build()
            .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                revision: 1,
                sheet_rect: sheet,
                axis: 1,
                closing_sign: 1.0,
                reach: 36.0,
                closing_only: true,
                grip_binding: 12,
                touch_slop: 8.0,
                hold_ns: 450 * ms,
                exclusions: None,
            }))
            .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
            configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
            scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
        });
        let touch = |slot, phase, pos, t_ms| TouchInput {
            slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms),
        };
        let frame = RouterInput::Touch {
            scale: 1.0,
            contacts: vec![
                touch(0, Down, [195.0, 220.0], 10),
                touch(0, Up, [195.0, 220.0], 20),
                touch(1, Down, [48.0, 434.0], 30),
            ],
        };
        assert!(content(&f.send(frame)).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(1)]));
        assert!(f.ui_rx.try_recv().is_err());

        assert!(content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch(1, Move, [48.0, 360.0], 40)] })).is_empty());
        assert!(content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch(1, Up, [48.0, 360.0], 50)] })).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        assert!(content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch(2, Down, [195.0, 220.0], 60)] })).is_empty());
        assert!(content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch(2, Move, [260.0, 220.0], 70)] })).is_empty());
        assert!(content(&f.send(RouterInput::Touch { scale: 1.0, contacts: vec![touch(2, Up, [260.0, 220.0], 80)] })).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 2);
    }

    #[test]
    fn routing_r3_buffered_down_pins_press_snapshot_and_unpins_on_flush_and_cancel() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        scene.hit_regions = hits.build()
            .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                revision: 1,
                sheet_rect: sheet,
                axis: 1,
                closing_sign: 1.0,
                reach: 36.0,
                closing_only: true,
                grip_binding: 12,
                touch_slop: 8.0,
                hold_ns: 450 * ms,
                exclusions: None,
            }))
            .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
            configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
            scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
        });
        let sample = |slot, phase, pos, t_ms| RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) },
        };

        assert!(content(&f.send(sample(0, Down, [48.0, 434.0], 10))).is_empty());
        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 1);
        assert!(content(&f.send(RouterInput::TouchFrame)).is_empty());
        assert!(content(&f.send(sample(0, Move, [48.0, 494.0], 20))).is_empty());
        assert!(content(&f.send(RouterInput::TouchFrame)).is_empty());
        assert!(content(&f.send(sample(0, Up, [48.0, 494.0], 30))).is_empty());
        assert!(content(&f.send(RouterInput::TouchFrame)).is_empty());
        assert_eq!(f.shared.ui.presentation().1, 2);

        assert!(content(&f.send(sample(1, Down, [48.0, 434.0], 40))).is_empty());
        f.shared.ui.publish_presented_hits(3, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 2);
        assert!(content(&f.send(RouterInput::TouchCancelAll { scale: 1.0, time: InputTimestamp::same(50 * ms) })).is_empty());
        assert_eq!(f.shared.ui.presentation().1, 3);
    }

    #[test]
    fn routing_r4_window_focus_false_cancels_once_and_suppresses_until_terminal() {
        use PointerPhase::{Cancel, Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        scene.hit_regions = hits.build()
            .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                revision: 1,
                sheet_rect: sheet,
                axis: 1,
                closing_sign: 1.0,
                reach: 36.0,
                closing_only: true,
                grip_binding: 12,
                touch_slop: 8.0,
                hold_ns: 450 * ms,
                exclusions: None,
            }))
            .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
        f.shared.ui.present_frame(&crate::state::Frame {
            content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
            configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
            scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
        });
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        assert!(content(&f.send(touch(0, Down, [48.0, 434.0], 10))).is_empty());
        assert!(content(&f.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(20 * ms) })).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::WindowFocus(false))));
        assert!(f.ui_rx.try_recv().is_err());
        assert!(content(&f.send(touch(0, Up, [48.0, 434.0], 30))).is_empty());
        assert!(f.ui_rx.try_recv().is_err());

        f.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 2);

        let down = content(&f.send(touch(1, Down, [120.0, 200.0], 40)));
        assert_eq!(down.len(), 1);
        let cancel = content(&f.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(50 * ms) }));
        assert_eq!(cancel.len(), 1);
        assert_eq!(cancel[0].phase, Cancel);
        assert_eq!(cancel[0].id, down[0].id);
        let repeat = content(&f.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(55 * ms) }));
        assert!(repeat.is_empty());
        assert!(content(&f.send(touch(1, Move, [140.0, 200.0], 60))).is_empty());
        assert!(content(&f.send(touch(1, Up, [140.0, 200.0], 70))).is_empty());
    }

    #[test]
    fn routing_r6_r8_deadline_tick_and_stationary_sample_preservation() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let present = |f: &RouterFixture, seq: u64, surfaces: Arc<[ctk_scene::SurfaceEntry]>| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: seq,
                    sheet_rect: sheet,
                    axis: 1,
                    closing_sign: 1.0,
                    reach: 36.0,
                    closing_only: true,
                    grip_binding: 12,
                    touch_slop: 8.0,
                    hold_ns: 600 * ms,
                    exclusions: None,
                }))
                .with_surfaces(surfaces, 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: seq,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        present(&f, 1, Arc::default());
        assert!(content(&f.send(touch(0, Down, [48.0, 434.0], 100))).is_empty());
        assert_eq!(f.router.next_deadline_ns(), Some(700 * ms));
        assert!(content(&f.send(RouterInput::Tick { time_ns: 699 * ms })).is_empty());
        let resolved = content(&f.send(RouterInput::Tick { time_ns: 700 * ms }));
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].phase, Down);
        assert_eq!(resolved[0].time.event_ns, 100 * ms);
        assert_eq!(f.router.next_deadline_ns(), None);
        let _ = f.send(touch(0, Up, [48.0, 434.0], 750));

        present(&f, 2, test_surface(2, ctk_scene::SurfacePreset::BlocksMouseAndFinger));
        assert!(content(&f.send(touch(1, Down, [48.0, 434.0], 800))).is_empty());
        assert_eq!(f.router.next_deadline_ns(), Some(1_400 * ms));
        assert!(content(&f.send(RouterInput::Tick { time_ns: 1_400 * ms })).is_empty());
        assert_eq!(f.router.next_deadline_ns(), None);
        let _ = f.send(touch(1, Up, [48.0, 434.0], 1_500));
        let _ = f.ui_rx.try_iter().count();

        present(&f, 3, Arc::default());
        assert!(content(&f.send(touch(2, Down, [48.0, 434.0], 201))).is_empty());
        assert!(content(&f.send(touch(2, Move, [48.0, 434.0], 205))).is_empty());
        assert!(content(&f.send(touch(2, Move, [48.0, 431.0], 210))).is_empty());
        assert!(content(&f.send(touch(2, Move, [48.0, 431.0], 215))).is_empty());
        let stream = content(&f.send(touch(2, Up, [48.0, 431.0], 220)));
        assert_eq!(
            stream.iter().map(|c| (c.phase, c.time.event_ns / ms)).collect::<Vec<_>>(),
            vec![(Down, 201), (Move, 205), (Move, 210), (Move, 215), (Up, 220)],
        );

        f.shared.ui.publish_presented_hits(4, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(f.shared.ui.presentation().1, 4);
    }

    #[test]
    fn r3_item3_focus_loss_retires_buffered_physical_terminal_and_unblocks_pinch() {
        use PointerPhase::{Cancel, Down, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sample = |slot, phase, pos, t_ms| RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput {
                slot,
                phase,
                position_logical: Some(pos),
                press_grant: None,
                time: InputTimestamp::same(t_ms * ms),
            },
        };

        let _ = f.send(sample(0, Down, [420.0, 200.0], 10));
        let down = content(&f.send(RouterInput::TouchFrame));
        assert_eq!(down.len(), 1);
        assert_eq!(down[0].phase, Down);

        assert!(content(&f.send(sample(0, Up, [420.0, 200.0], 20))).is_empty());
        assert!(content(&f.send(sample(1, Down, [480.0, 220.0], 21))).is_empty());

        let blur_actions = f.send(RouterInput::WindowFocus {
            focused: false,
            scale: 1.0,
            time: InputTimestamp::same(30 * ms),
        });
        let cancel_idx = blur_actions.iter().position(|a| matches!(a, RouterAction::ContentTouch(c) if c.len() == 1 && c[0].phase == Cancel && c[0].id == down[0].id)).expect("ContentTouch(Cancel)");
        let blur_idx = blur_actions.iter().position(|a| matches!(a, RouterAction::ContentBlur)).expect("ContentBlur");
        assert!(cancel_idx < blur_idx, "ContentTouch(Cancel) must precede ContentBlur: {blur_actions:?}");

        let _ = f.send(RouterInput::WindowFocus {
            focused: true,
            scale: 1.0,
            time: InputTimestamp::same(40 * ms),
        });
        assert!(content(&f.send(RouterInput::TouchFrame)).is_empty());

        let pinch = f.send(RouterInput::Pinch {
            phase: GesturePhase::Begin,
            origin_logical: Some([450.0, 200.0]),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: Some(1.0),
            rotation_radians: 0.0,
            time_ns: 50 * ms,
            explicit_end: true,
        });
        assert!(
            pinch.iter().any(|a| matches!(a, RouterAction::ContentPinch { phase: GesturePhase::Begin, .. })),
            "buffered physical Up retired on focus loss must unblock subsequent Pinch: {pinch:?}",
        );

        let _ = f.send(sample(2, Down, [420.0, 200.0], 60));
        let down2 = content(&f.send(RouterInput::TouchFrame));
        assert_eq!(down2.len(), 1);
        let lc_actions = f.send(RouterInput::Lifecycle {
            state: crate::lifecycle::Lifecycle::Inactive,
            scale: 1.0,
            time: InputTimestamp::same(70 * ms),
        });
        let lc_cancel = lc_actions.iter().position(|a| matches!(a, RouterAction::ContentTouch(c) if c.len() == 1 && c[0].phase == Cancel && c[0].id == down2[0].id)).expect("lifecycle ContentTouch(Cancel)");
        let lc_blur = lc_actions.iter().position(|a| matches!(a, RouterAction::ContentBlur)).expect("lifecycle ContentBlur");
        assert!(lc_cancel < lc_blur, "lifecycle ContentTouch(Cancel) must precede ContentBlur: {lc_actions:?}");
    }

    #[test]
    fn r3_item4_focus_loss_suppresses_cancelled_pen_capture_through_physical_terminal() {
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        f.shared.ui.set_hit_regions(hits.build());

        assert!(!f.pen(7, PenPhase::Down, [48.0, 500.0], 10 * ms).0);
        let _ = f.ui_rx.try_iter().count();

        let _ = f.send(RouterInput::WindowFocus {
            focused: false,
            scale: 1.0,
            time: InputTimestamp::same(20 * ms),
        });
        let ui_msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Pen { tool_id: 7 }, .. })));

        assert!(!f.pen(7, PenPhase::Move, [48.0, 200.0], 30 * ms).0, "suppressed pen Move after focus loss must not reach content");
        assert!(!f.pen(7, PenPhase::Up, [48.0, 200.0], 40 * ms).0, "suppressed pen Up after focus loss must not reach content");

        let _ = f.send(RouterInput::WindowFocus {
            focused: true,
            scale: 1.0,
            time: InputTimestamp::same(50 * ms),
        });
        assert!(f.pen(7, PenPhase::Down, [120.0, 200.0], 60 * ms).0, "fresh pen Down on canvas after suppressed terminal must draw normally");
    }

    #[test]
    fn r3_item6_consuming_pending_edge_releases_pin_and_history_on_expiry() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let mut f = RouterFixture::new();
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let present = |f: &RouterFixture, seq: u64, hold_ms: u64| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: 1,
                    sheet_rect: sheet,
                    axis: 1,
                    closing_sign: 1.0,
                    reach: 36.0,
                    closing_only: true,
                    grip_binding: 12,
                    touch_slop: 8.0,
                    hold_ns: hold_ms * ms,
                    exclusions: None,
                }))
                .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: seq,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        present(&f, 1, 450);
        assert!(content(&f.send(touch(0, Down, [48.0, 434.0], 100))).is_empty());
        present(&f, 2, 450);
        assert_eq!(f.shared.ui.presentation().1, 1);
        assert_eq!(f.router.next_deadline_ns(), Some(550 * ms));

        for step in 1..=10u64 {
            assert!(content(&f.send(touch(0, Move, [48.0, 434.0], 100 + step * 40))).is_empty());
        }
        assert_eq!(f.router.pending_edge.as_ref().unwrap().record.moves.len(), 10);

        assert!(content(&f.send(RouterInput::Tick { time_ns: 550 * ms })).is_empty());
        assert_eq!(f.shared.ui.presentation().1, 2, "consuming edge must release layout pin at hold_ns");

        for step in 0..=80u64 {
            assert!(content(&f.send(touch(0, Move, [48.0, 434.0], 610 + step * 20))).is_empty());
        }
        assert!(content(&f.send(RouterInput::Tick { time_ns: 2_300 * ms })).is_empty());
        assert!(f.router.pending_edge.as_ref().unwrap().record.moves.is_empty(), "moves must clear once chord window expires");
        assert_eq!(f.router.next_deadline_ns(), None);

        let _ = f.ui_rx.try_iter().count();
        assert!(content(&f.send(touch(0, Up, [48.0, 434.0], 2_350))).is_empty());
        assert!(matches!(f.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(1)]));

        let mut f2 = RouterFixture::new();
        present(&f2, 1, 450);
        assert!(content(&f2.send(touch(0, Down, [48.0, 434.0], 100))).is_empty());
        assert!(content(&f2.send(touch(0, Move, [48.0, 434.0], 250))).is_empty());
        assert!(content(&f2.send(touch(0, Move, [48.0, 433.0], 400))).is_empty());
        let chord = content(&f2.send(touch(1, Down, [220.0, 220.0], 590)));
        assert_eq!(
            chord.iter().map(|c| (c.phase, c.time.event_ns / ms, c.navigation_only)).collect::<Vec<_>>(),
            vec![(Down, 100, true), (Move, 250, true), (Move, 400, true), (Down, 590, true)],
        );

        let mut f3 = RouterFixture::new();
        present(&f3, 1, 450);
        assert!(content(&f3.send(touch(0, Down, [48.0, 200.0], 100))).is_empty());
        assert!(content(&f3.send(touch(0, Move, [48.0, 200.0], 250))).is_empty());
        assert_eq!(f3.router.pending_dismiss.as_ref().unwrap().record.moves.len(), 1);
        assert_eq!(f3.router.next_deadline_ns(), None);
        assert!(content(&f3.send(RouterInput::Tick { time_ns: 100 * ms + ctk::CHORD_NS + 1 })).is_empty());
        assert_eq!(f3.router.pending_dismiss.as_ref().unwrap().record.moves.len(), 1);
        assert!(content(&f3.send(touch(0, Move, [48.0, 200.0], 100 + ctk::CHORD_NS / ms + 1))).is_empty());
        assert!(f3.router.pending_dismiss.as_ref().unwrap().record.moves.is_empty());
        assert_eq!(f3.router.next_deadline_ns(), None);
        let _ = f3.ui_rx.try_iter().count();
        assert!(content(&f3.send(touch(0, Up, [48.0, 200.0], 900))).is_empty());
        assert!(matches!(f3.ui_rx.try_recv(), Ok(ShellUiMsg::SurfacesDismissed { ids, .. }) if ids.as_ref() == [ctk_scene::SurfaceId::session(1)]));
    }

    #[test]
    fn r4_item2_tick_never_truncates_valid_chord_for_queued_sample_or_delayed_touch_at() {
        use PointerPhase::{Down, Move};
        let ms = 1_000_000u64;
        let present = |f: &RouterFixture, seq: u64| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: 1, sheet_rect: sheet, axis: 1, closing_sign: 1.0, reach: 36.0,
                    closing_only: true, grip_binding: 9, touch_slop: 8.0, hold_ns: 450 * ms, exclusions: None,
                }))
                .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: seq,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let dismissals = |f: &RouterFixture| {
            f.ui_rx.try_iter().filter(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. })).count()
        };

        for (label, down_pos) in [("PendingEdge", [48.0, 434.0]), ("PendingDismiss", [48.0, 200.0])] {
            for second_ms in [590u64, 600, 601] {
                let expect_chord = second_ms <= 600;
                let expected = if expect_chord {
                    vec![(Down, 100, true), (Move, 250, true), (Move, 400, true), (Down, second_ms, true)]
                } else {
                    Vec::new()
                };
                let expected_dismissals = usize::from(!expect_chord);

                for with_tick_601 in [false, true] {
                    let mut f = RouterFixture::new();
                    present(&f, 1);
                    assert!(content(&f.send(touch(0, Down, down_pos, 100))).is_empty());
                    present(&f, 2);
                    assert!(content(&f.send(touch(0, Move, down_pos, 250))).is_empty());
                    assert!(content(&f.send(touch(0, Move, down_pos, 400))).is_empty());
                    assert!(content(&f.send(RouterInput::Tick { time_ns: 550 * ms })).is_empty());
                    assert_eq!(f.shared.ui.presentation().1, 2, "{label}: hold tick releases edge pin");
                    let _ = dismissals(&f);
                    let mut emitted = content(&f.send(RouterInput::TouchSample {
                        scale: 1.0,
                        contact: TouchInput { slot: 1, phase: Down, position_logical: Some([220.0, 220.0]), press_grant: None, time: InputTimestamp::same(second_ms * ms) },
                    }));
                    if with_tick_601 {
                        emitted.extend(content(&f.send(RouterInput::Tick { time_ns: 601 * ms })));
                    }
                    emitted.extend(content(&f.send(RouterInput::TouchFrame)));
                    let got: Vec<_> = emitted.iter().map(|c| (c.phase, c.time.event_ns / ms, c.navigation_only)).collect();
                    assert_eq!(got, expected, "{label} queued TouchSample({second_ms}) with_tick_601={with_tick_601}");
                    assert_eq!(dismissals(&f), 0, "{label} queued TouchSample({second_ms}) with_tick_601={with_tick_601} before lift");
                    let _ = f.send(touch(0, PointerPhase::Up, down_pos, second_ms + 20));
                    let _ = f.send(touch(1, PointerPhase::Up, [220.0, 220.0], second_ms + 30));
                    assert_eq!(dismissals(&f), expected_dismissals, "{label} queued TouchSample({second_ms}) with_tick_601={with_tick_601} dismissals");
                    assert_eq!(f.shared.ui.presentation().1, 2);
                }

                for with_tick_601 in [false, true] {
                    let mut f = RouterFixture::new();
                    present(&f, 1);
                    assert!(content(&f.send(touch(0, Down, down_pos, 100))).is_empty());
                    present(&f, 2);
                    assert!(content(&f.send(touch(0, Move, down_pos, 250))).is_empty());
                    assert!(content(&f.send(touch(0, Move, down_pos, 400))).is_empty());
                    assert!(content(&f.send(RouterInput::Tick { time_ns: 550 * ms })).is_empty());
                    assert_eq!(f.shared.ui.presentation().1, 2, "{label}: hold tick releases edge pin");
                    let _ = dismissals(&f);
                    let pin = PinnedPresentation::pin(&f.shared);
                    if with_tick_601 {
                        assert!(content(&f.send(RouterInput::Tick { time_ns: 601 * ms })).is_empty());
                    }
                    let frame = RouterInput::touch_frame(
                        1.0,
                        vec![TouchInput {
                            slot: 1, phase: Down, position_logical: Some([220.0, 220.0]), press_grant: None,
                            time: InputTimestamp { event_ns: second_ms * ms, receipt_ns: 605 * ms },
                        }],
                    ).unwrap();
                    let mut actions = Vec::new();
                    f.router.handle_pinned(frame, Some(pin.snapshot()), |a| actions.push(a));
                    drop(pin);
                    let emitted = content(&actions);
                    let got: Vec<_> = emitted.iter().map(|c| (c.phase, c.time.event_ns / ms, c.navigation_only)).collect();
                    assert_eq!(got, expected, "{label} pinned TouchAt({second_ms}, 605) with_tick_601={with_tick_601}");
                    assert_eq!(dismissals(&f), 0, "{label} pinned TouchAt({second_ms}, 605) with_tick_601={with_tick_601} before lift");
                    let _ = f.send(touch(0, PointerPhase::Up, down_pos, second_ms + 20));
                    let _ = f.send(touch(1, PointerPhase::Up, [220.0, 220.0], second_ms + 30));
                    assert_eq!(dismissals(&f), expected_dismissals, "{label} pinned TouchAt({second_ms}, 605) with_tick_601={with_tick_601} dismissals");
                    assert_eq!(f.shared.ui.presentation().1, 2);
                }
            }
        }
    }

    #[test]
    fn r4_item4_focus_loss_retires_only_the_buffered_palm_lift() {
        use PointerPhase::{Down, Up};
        let ms = 1_000_000u64;
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.5 } else { 0.0 },
                tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        let mut f = RouterFixture::new();
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });
        let _ = send_pen(&mut f, PenPhase::Down, [700.0, 450.0], 10);
        assert!(content(&f.send(touch(1, Down, [780.0, 500.0], 30))).is_empty());
        assert!(content(&f.send(touch(2, Down, [800.0, 520.0], 32))).is_empty());

        let _ = f.send(RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot: 1, phase: Up, position_logical: Some([780.0, 500.0]), press_grant: None, time: InputTimestamp::same(40 * ms) },
        });
        let _ = f.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(50 * ms) });
        assert!(content(&f.send(touch(3, Down, [790.0, 510.0], 60))).is_empty(), "slot 2 still rests");
        assert!(content(&f.send(touch(3, Up, [790.0, 510.0], 70))).is_empty());

        assert!(content(&f.send(touch(2, Up, [800.0, 520.0], 120))).is_empty());
        assert_eq!(content(&f.send(touch(4, Down, [790.0, 510.0], 130))).len(), 1, "focus loss retired slot 1");
    }

    #[test]
    fn r4_pen_hover_and_down_discard_pending_edge_and_dismiss_in_either_zone() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let present = |f: &RouterFixture, seq: u64| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: 1, sheet_rect: sheet, axis: 1, closing_sign: 1.0, reach: 36.0,
                    closing_only: true, grip_binding: 9, touch_slop: 8.0, hold_ns: 450 * ms, exclusions: None,
                }))
                .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::BlocksMouseAndFinger), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: seq,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if phase == PenPhase::Down { 0.5 } else { 0.0 },
                tilt: [0.35, 0.0], twist: 0.0, distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };

        for (kind, down_pos) in [("PendingEdge", [48.0, 434.0]), ("PendingDismiss", [48.0, 200.0])] {
            for pen_phase in [PenPhase::Hover, PenPhase::Down] {
                for (zone, pen_pos) in [("in_zone", [48.0, 433.0]), ("out_of_zone", [330.0, 100.0])] {
                    let mut f = RouterFixture::new();
                    f.shared.ui.set_palm(crate::state::PresentedPalm {
                        policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                        pen_seen: true,
                    });
                    present(&f, 1);
                    assert!(content(&f.send(touch(0, Down, down_pos, 100))).is_empty());
                    present(&f, 2);
                    if kind == "PendingEdge" {
                        assert_eq!(f.shared.ui.presentation().1, 1);
                    }
                    let _ = f.ui_rx.try_iter().count();
                    let on_pen = content(&send_pen(&mut f, pen_phase, pen_pos, 150));
                    assert!(on_pen.is_empty(), "{kind} {pen_phase:?} {zone}: must not emit content Cancel for unseen pending Down: {on_pen:?}");
                    assert_eq!(f.shared.ui.presentation().1, 2, "{kind} {pen_phase:?} {zone}: pen arrival must release edge pin immediately");
                    assert!(f.router.pending_edge.is_none() && f.router.pending_dismiss.is_none());

                    let _ = f.ui_rx.try_iter().count();
                    let moved = content(&f.send(touch(0, Move, [down_pos[0], down_pos[1] - 40.0], 175)));
                    let lifted = content(&f.send(touch(0, Up, [down_pos[0], down_pos[1] - 40.0], 200)));
                    assert!(moved.is_empty() && lifted.is_empty(), "{kind} {pen_phase:?} {zone}: discarded pending touch stays suppressed until physical Up");
                    let dismissed = f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. }));
                    assert!(!dismissed, "{kind} {pen_phase:?} {zone}: discarded pending touch must not dismiss on Up");
                }
            }
        }
    }

    #[test]
    fn r5_item4_edge_exclusion_predicate_runs_outside_input_lock_with_pinned_snapshot() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use PointerPhase::Down;

        struct LockProbe {
            shared: Arc<RuntimeCore>,
            exclude: bool,
            calls: AtomicUsize,
            lock_free: AtomicBool,
            scene1_pinned: AtomicBool,
        }

        impl std::fmt::Debug for LockProbe {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct("LockProbe").field("exclude", &self.exclude).finish()
            }
        }

        impl ctk_scene::PointHitTest for LockProbe {
            fn contains(&self, _: [f32; 2]) -> bool {
                self.calls.fetch_add(1, Ordering::Relaxed);
                let free = self.shared.ui.input_pins.try_lock().is_ok();
                self.lock_free.store(free, Ordering::Relaxed);
                if free {
                    let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
                    scene.hit_regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build()
                        .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::Passes), 8.0);
                    self.shared.ui.present_frame(&crate::state::Frame {
                        content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 2,
                        configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                        scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
                    });
                    self.scene1_pinned.store(self.shared.ui.presentation().1 == 1, Ordering::Relaxed);
                }
                self.exclude
            }
        }

        let ms = 1_000_000u64;
        let setup = |exclude: bool| {
            let f = RouterFixture::new();
            let probe = Arc::new(LockProbe {
                shared: Arc::clone(&f.shared),
                exclude,
                calls: AtomicUsize::new(0),
                lock_free: AtomicBool::new(false),
                scene1_pinned: AtomicBool::new(false),
            });
            let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: 1, sheet_rect: sheet, axis: 1, closing_sign: 1.0, reach: 36.0,
                    closing_only: true, grip_binding: 9, touch_slop: 8.0, hold_ns: 450 * ms,
                    exclusions: Some(ctk_scene::SharedHitTest(probe.clone())),
                }))
                .with_surfaces(test_surface(1, ctk_scene::SurfacePreset::Passes), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
            (f, probe)
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };

        let (mut f_out, p_out) = setup(false);
        assert_eq!(content(&f_out.send(touch(0, Down, [48.0, 200.0], 100))).len(), 1);
        assert_eq!(p_out.calls.load(Ordering::Relaxed), 0, "press outside strip must skip exclusions predicate");

        let (mut f_admit, p_admit) = setup(false);
        assert!(content(&f_admit.send(touch(0, Down, [48.0, 434.0], 100))).is_empty());
        assert_eq!(p_admit.calls.load(Ordering::Relaxed), 1);
        assert!(p_admit.lock_free.load(Ordering::Relaxed), "exclusions predicate must run outside input_pins lock");
        assert!(p_admit.scene1_pinned.load(Ordering::Relaxed), "press snapshot must stay pinned during predicate");
        assert_eq!(f_admit.router.pending_edge.as_ref().map(|p| p.candidate.revision), Some(1));
        assert_eq!(f_admit.shared.ui.presentation().1, 1, "admitted edge must transfer pin to pending_edge");
        let _ = f_admit.send(touch(0, PointerPhase::Cancel, [48.0, 434.0], 120));
        assert_eq!(f_admit.shared.ui.presentation().1, 2, "cancelling pending_edge must release pin");

        let (mut f_excl, p_excl) = setup(true);
        let emitted = content(&f_excl.send(touch(0, Down, [48.0, 434.0], 100)));
        assert_eq!(emitted.len(), 1, "excluded press routes straight to content");
        assert_eq!(p_excl.calls.load(Ordering::Relaxed), 1);
        assert!(p_excl.lock_free.load(Ordering::Relaxed), "exclusions predicate must run outside input_pins lock");
        assert!(p_excl.scene1_pinned.load(Ordering::Relaxed), "press snapshot must stay pinned during predicate");
        assert!(f_excl.router.pending_edge.is_none());
        assert_eq!(f_excl.shared.ui.presentation().1, 2, "rejected edge must release its temporary pin");
        assert!(f_excl.ui_rx.try_recv().is_err(), "deferred content dismissal must wait for lift");
        assert_eq!(content(&f_excl.send(touch(0, PointerPhase::Up, [48.0, 434.0], 120))).len(), 1);
        assert!(
            f_excl.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::session(1)])),
            "rejected edge must preserve scene 1 content_dismissal from the same press snapshot and commit at lift",
        );
    }

    #[test]
    fn item9_outside_touch_and_pen_dismiss_at_lift_and_cancelled_contact_never_dismisses() {
        use PointerPhase::{Cancel, Down, Leave, Move, Up};
        let ms = 1_000_000u64;
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let tile = Rect::new(10.0, 10.0, 48.0, 48.0);
        let present = |f: &RouterFixture, seq: u64, menu_gen: Option<u64>, transient: Option<(u64, bool)>, content_gen: Option<(u64, bool, bool)>| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            let _ = hits.push(tile, true, None);
            let mut surfaces = Vec::new();
            if let Some((generation, chord, consume_pen)) = content_gen {
                let (id, preset) = if !chord {
                    (ctk_scene::SurfaceId::popover(generation), ctk_scene::SurfacePreset::POPUP_MODAL)
                } else if consume_pen {
                    (ctk_scene::SurfaceId::session(generation), ctk_scene::SurfacePreset::BlocksAll)
                } else {
                    (ctk_scene::SurfaceId::session(generation), ctk_scene::SurfacePreset::BlocksMouseAndFinger)
                };
                surfaces.push(ctk_scene::SurfaceEntry::new(id, preset));
            }
            if let Some((generation, consume_outside)) = transient {
                let pop = hits.push(Rect::new(200.0, 50.0, 120.0, 120.0), true, None);
                let pop_id = ctk_scene::SurfaceId::popover(generation);
                hits.set_surface(pop, Some(pop_id));
                surfaces.push(ctk_scene::SurfaceEntry::new(
                    pop_id,
                    if consume_outside { ctk_scene::SurfacePreset::POPUP_MODAL } else { ctk_scene::SurfacePreset::POPUP_PASS_THROUGH },
                ));
            }
            if let Some(generation) = menu_gen {
                surfaces.push(test_menu_surface(generation, None));
            }
            scene.hit_regions = hits.build().with_surfaces(Arc::from(surfaces), 8.0);
            if let Some(generation) = menu_gen {
                scene.hit_regions.4 = Some(ctk_scene::PresentedMenu {
                    generation,
                    panes: Arc::from([ctk_scene::PresentedMenuPane {
                        id: 1, rows_id: 1,
                        outline: ctk_scene::PopupOutline::rectangular(Rect::new(200.0, 50.0, 120.0, 120.0)),
                        rows: Arc::from([]),
                    }]),
                });
            }
            if let Some((generation, _, _)) = content_gen {
                scene.hit_regions = scene.hit_regions
                    .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                        revision: generation, sheet_rect: sheet, axis: 1, closing_sign: 1.0, reach: 36.0,
                        closing_only: true, grip_binding: 9, touch_slop: 8.0, hold_ns: 450 * ms, exclusions: None,
                    }));
            }
            f.shared.ui.set_live_surfaces(scene.hit_regions.surfaces().iter().map(|s| s.id).collect());
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: seq,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_pen = |f: &mut RouterFixture, tool: u64, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.6 } else { 0.0 },
                tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(tool).or_default();
            let batch = test_batch_with(norm, tool, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let drain_dismissals = |f: &RouterFixture| -> Vec<ShellUiMsg> {
            f.ui_rx.try_iter().filter(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. })).collect()
        };

        for (label, down_pos, move_pos, chord) in [
            ("d1_direct_popup_dismissal", [48.0, 200.0], [72.0, 200.0], false),
            ("d3_chord_past_slop", [48.0, 200.0], [72.0, 200.0], true),
            ("d2_strip_declined_horizontal", [48.0, 434.0], [72.0, 434.0], true),
        ] {
            for cancel_kind in ["cancel", "leave", "blur", "cancel_all"] {
                let mut f = RouterFixture::new();
                present(&f, 1, None, None, Some((1, chord, true)));
                assert!(content(&f.send(touch(0, Down, down_pos, 10))).is_empty());
                assert!(drain_dismissals(&f).is_empty(), "{label} {cancel_kind}: Down must not dismiss");
                assert!(content(&f.send(touch(0, Move, move_pos, 20))).is_empty());
                assert!(drain_dismissals(&f).is_empty(), "{label} {cancel_kind}: Move must not dismiss");
                match cancel_kind {
                    "cancel" => assert!(content(&f.send(touch(0, Cancel, move_pos, 30))).is_empty()),
                    "leave" => assert!(content(&f.send(touch(0, Leave, move_pos, 30))).is_empty()),
                    "blur" => {
                        let _ = f.send(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(30 * ms) });
                        assert!(content(&f.send(touch(0, Up, move_pos, 40))).is_empty());
                    }
                    "cancel_all" => assert!(content(&f.send(RouterInput::TouchCancelAll { scale: 1.0, time: InputTimestamp::same(30 * ms) })).is_empty()),
                    _ => unreachable!(),
                }
                assert!(drain_dismissals(&f).is_empty(), "{label} {cancel_kind}: cancelled contact must never dismiss");
            }

            let expected_id = if chord { ctk_scene::SurfaceId::session(1) } else { ctk_scene::SurfaceId::popover(1) };
            let mut f = RouterFixture::new();
            present(&f, 1, None, None, Some((1, chord, true)));
            assert!(content(&f.send(touch(0, Down, down_pos, 10))).is_empty());
            assert!(content(&f.send(touch(0, Move, move_pos, 20))).is_empty());
            assert!(drain_dismissals(&f).is_empty(), "{label}: must stay pending before Up");
            assert!(content(&f.send(touch(0, Up, move_pos, 30))).is_empty());
            assert!(matches!(drain_dismissals(&f).as_slice(), [ShellUiMsg::SurfacesDismissed { ids, .. }] if ids.as_ref() == [expected_id]),
                "{label}: Up commits pending content dismissal");

            let mut f_stale = RouterFixture::new();
            present(&f_stale, 1, None, None, Some((1, chord, true)));
            assert!(content(&f_stale.send(touch(0, Down, down_pos, 10))).is_empty());
            assert!(content(&f_stale.send(touch(0, Move, move_pos, 20))).is_empty());
            present(&f_stale, 2, None, None, Some((2, chord, true)));
            assert!(content(&f_stale.send(touch(0, Up, move_pos, 30))).is_empty());
            assert!(
                drain_dismissals(&f_stale).is_empty(),
                "{label}: stale generation must not dismiss newer surface at Up",
            );
        }

        for is_pen in [false, true] {
            let mut f = RouterFixture::new();
            present(&f, 1, Some(10), Some((11, true)), None);
            if is_pen {
                let _ = send_pen(&mut f, 1, PenPhase::Down, [48.0, 200.0], 10);
                assert!(drain_dismissals(&f).is_empty(), "pen menu+transient Down must not dismiss");
                let _ = send_pen(&mut f, 1, PenPhase::Cancel, [48.0, 200.0], 20);
                assert!(drain_dismissals(&f).is_empty(), "pen menu+transient Cancel must not dismiss");
                let _ = send_pen(&mut f, 1, PenPhase::Down, [48.0, 200.0], 30);
                assert!(drain_dismissals(&f).is_empty());
                let _ = send_pen(&mut f, 1, PenPhase::Up, [48.0, 200.0], 40);
            } else {
                let _ = f.send(touch(0, Down, [48.0, 200.0], 10));
                assert!(drain_dismissals(&f).is_empty(), "touch menu+transient Down must not dismiss");
                let _ = f.send(touch(0, Cancel, [48.0, 200.0], 20));
                assert!(drain_dismissals(&f).is_empty(), "touch menu+transient Cancel must not dismiss");
                let _ = f.send(touch(1, Down, [48.0, 200.0], 30));
                assert!(drain_dismissals(&f).is_empty());
                let _ = f.send(touch(1, Up, [48.0, 200.0], 40));
            }
            let msgs = drain_dismissals(&f);
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&ctk_scene::SurfaceId::menu(10)))), "is_pen={is_pen}: Up dismisses menu");
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&ctk_scene::SurfaceId::popover(11)))), "is_pen={is_pen}: Up dismisses transient");

            for (target_label, pt) in [("ui_control", [24.0, 24.0]), ("canvas", [48.0, 200.0])] {
                let mut f_tr = RouterFixture::new();
                present(&f_tr, 1, None, Some((20, false)), None);
                if is_pen {
                    let _ = send_pen(&mut f_tr, 2, PenPhase::Down, pt, 10);
                    assert!(drain_dismissals(&f_tr).is_empty(), "pen {target_label}: Down must defer transient");
                    let _ = send_pen(&mut f_tr, 2, PenPhase::Cancel, pt, 20);
                    assert!(drain_dismissals(&f_tr).is_empty(), "pen {target_label}: Cancel must drop deferred transient");
                    let _ = send_pen(&mut f_tr, 2, PenPhase::Down, pt, 30);
                    assert!(drain_dismissals(&f_tr).is_empty());
                    let _ = send_pen(&mut f_tr, 2, PenPhase::Up, pt, 40);
                } else {
                    let _ = f_tr.send(touch(0, Down, pt, 10));
                    assert!(drain_dismissals(&f_tr).is_empty(), "touch {target_label}: Down must defer transient");
                    let _ = f_tr.send(touch(0, Cancel, pt, 20));
                    assert!(drain_dismissals(&f_tr).is_empty(), "touch {target_label}: Cancel must drop deferred transient");
                    let _ = f_tr.send(touch(1, Down, pt, 30));
                    assert!(drain_dismissals(&f_tr).is_empty());
                    let _ = f_tr.send(touch(1, Up, pt, 40));
                }
                assert!(matches!(drain_dismissals(&f_tr).as_slice(), [ShellUiMsg::SurfacesDismissed { ids, .. }] if ids.as_ref() == [ctk_scene::SurfaceId::popover(20)]),
                    "is_pen={is_pen} {target_label}: Up commits deferred transient");

                let mut f_tr_stale = RouterFixture::new();
                present(&f_tr_stale, 1, None, Some((20, false)), None);
                if is_pen {
                    let _ = send_pen(&mut f_tr_stale, 3, PenPhase::Down, pt, 10);
                    present(&f_tr_stale, 2, None, Some((21, false)), None);
                    let _ = send_pen(&mut f_tr_stale, 3, PenPhase::Up, pt, 20);
                } else {
                    let _ = f_tr_stale.send(touch(0, Down, pt, 10));
                    present(&f_tr_stale, 2, None, Some((21, false)), None);
                    let _ = f_tr_stale.send(touch(0, Up, pt, 20));
                }
                assert!(drain_dismissals(&f_tr_stale).is_empty(),
                    "is_pen={is_pen} {target_label}: stale transient generation must not dismiss newer transient");
            }
        }

        let mut f_mouse = RouterFixture::new();
        present(&f_mouse, 1, Some(30), None, None);
        let _ = f_mouse.send(pointer_enter([48.0, 200.0]));
        let _ = f_mouse.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(10 * ms),
        });
        assert!(matches!(drain_dismissals(&f_mouse).as_slice(), [ShellUiMsg::SurfacesDismissed { ids, .. }] if ids.as_ref() == [ctk_scene::SurfaceId::menu(30)]),
            "mouse keeps press-time menu dismissal");
        let _ = f_mouse.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: false, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(20 * ms),
        });
        present(&f_mouse, 2, None, None, Some((31, true, true)));
        let _ = f_mouse.send(RouterInput::PointerButton {
            button: MouseButton::Primary, pressed: true, scale: 1.0,
            modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(30 * ms),
        });
        assert!(matches!(drain_dismissals(&f_mouse).as_slice(), [ShellUiMsg::SurfacesDismissed { ids, .. }] if ids.as_ref() == [ctk_scene::SurfaceId::session(31)]),
            "mouse keeps press-time content dismissal");
    }

    #[test]
    fn item9_palm_interaction_with_pending_outside_dismissal() {
        use PointerPhase::{Down, Move, Up};
        let ms = 1_000_000u64;
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let present = |f: &RouterFixture, chord: bool| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            let entry = if chord {
                ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::session(1), ctk_scene::SurfacePreset::BlocksMouseAndFinger)
            } else {
                ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::popover(1), ctk_scene::SurfacePreset::POPUP_MODAL)
            };
            scene.hit_regions = hits.build().with_surfaces(Arc::from([entry]), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
            f.shared.ui.set_palm(crate::state::PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if phase == PenPhase::Down { 0.5 } else { 0.0 },
                tilt: [0.35, 0.0], twist: 0.0, distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let content_dismissals = |f: &RouterFixture| -> usize {
            f.ui_rx.try_iter().filter(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. })).count()
        };

        for chord in [false, true] {
            let mut f_palm = RouterFixture::new();
            present(&f_palm, chord);
            assert!(content(&f_palm.send(touch(0, Down, [220.0, 260.0], 10))).is_empty());
            if chord {
                assert!(content(&f_palm.send(touch(0, Move, [240.0, 260.0], 20))).is_empty());
            }
            assert_eq!(content_dismissals(&f_palm), 0);
            assert!(content(&send_pen(&mut f_palm, PenPhase::Hover, [180.0, 210.0], 30)).is_empty());
            assert_eq!(content_dismissals(&f_palm), 0, "chord={chord}: in-zone pen hover cancels pending palm without dismissing");
            assert!(content(&f_palm.send(touch(0, Up, [240.0, 260.0], 40))).is_empty());
            assert_eq!(content_dismissals(&f_palm), 0, "chord={chord}: cancelled palm lift must do nothing");

            let mut f_land = RouterFixture::new();
            present(&f_land, chord);
            assert!(content(&f_land.send(touch(0, Down, [48.0, 200.0], 10))).is_empty());
            if chord {
                assert!(content(&f_land.send(touch(0, Move, [68.0, 200.0], 20))).is_empty());
            }
            assert_eq!(content_dismissals(&f_land), 0);
            let _ = send_pen(&mut f_land, PenPhase::Down, [200.0, 600.0], 30);
            assert_eq!(content_dismissals(&f_land), 0, "chord={chord}: pen landing KeepView-cancels out-of-zone finger without dismissing");
            assert!(content(&f_land.send(touch(0, Up, [68.0, 200.0], 40))).is_empty());
            assert_eq!(content_dismissals(&f_land), 0, "chord={chord}: KeepView-cancelled finger lift must keep drawer open");

            let mut f_hover = RouterFixture::new();
            present(&f_hover, chord);
            assert!(content(&f_hover.send(touch(0, Down, [48.0, 200.0], 10))).is_empty());
            if chord {
                assert!(content(&f_hover.send(touch(0, Move, [68.0, 200.0], 20))).is_empty());
            }
            assert_eq!(content_dismissals(&f_hover), 0);
            assert!(content(&send_pen(&mut f_hover, PenPhase::Hover, [330.0, 100.0], 30)).is_empty());
            assert_eq!(content_dismissals(&f_hover), 0, "chord={chord}: out-of-zone finger stays open until lift while pen hovers");
            assert!(content(&f_hover.send(touch(0, Up, [68.0, 200.0], 40))).is_empty());
            assert_eq!(content_dismissals(&f_hover), 1, "chord={chord}: out-of-zone finger lifting while pen only hovers must close at lift");
        }
    }

    #[test]
    fn item9_d2_d3_and_nonconsuming_content_dismissals_commit_at_lift_and_drop_on_cancel() {
        use PointerPhase::{Cancel, Down, Move, Up};
        let ms = 1_000_000u64;
        let sheet = Rect::new(0.0, 446.0, 390.0, 398.0);
        let present = |f: &RouterFixture, consume_touch: bool, consume_pen: bool, _chord: bool| {
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(390.0, 844.0), 1.0);
            let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let _ = hits.push(sheet, true, None);
            let preset = match (consume_touch, consume_pen) {
                (true, true) => ctk_scene::SurfacePreset::BlocksAll,
                (true, false) => ctk_scene::SurfacePreset::BlocksMouseAndFinger,
                (false, _) => ctk_scene::SurfacePreset::Passes,
            };
            scene.hit_regions = hits.build()
                .with_edge_candidate(Some(ctk_scene::PresentedEdgeCandidate {
                    revision: 1, sheet_rect: sheet, axis: 1, closing_sign: 1.0, reach: 36.0,
                    closing_only: true, grip_binding: 9, touch_slop: 8.0, hold_ns: 450 * ms, exclusions: None,
                }))
                .with_surfaces(test_surface(1, preset), 8.0);
            f.shared.ui.present_frame(&crate::state::Frame {
                content_gesture: None, editor_edge_back: None, platform: Arc::default(), scene_seq: 1,
                configure_generation: 1, glass_still: None, hides_content: false, covers_canvas: false,
                scene, direct_scroll_targets: Vec::new(), chrome_backdrop: None,
            });
        };
        let touch = |slot, phase, pos, t_ms| RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
        };
        let send_pen = |f: &mut RouterFixture, tool: u64, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = content_input::Sample {
                position: pos, pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.6 } else { 0.0 },
                tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(tool).or_default();
            let batch = test_batch_with(norm, tool, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let dismissals = |f: &RouterFixture| -> usize {
            f.ui_rx.try_iter().filter(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [ctk_scene::SurfaceId::session(1)])).count()
        };

        for cancel in [false, true] {
            let mut f = RouterFixture::new();
            present(&f, true, true, true);
            assert!(content(&f.send(touch(0, Down, [48.0, 200.0], 10))).is_empty());
            assert!(content(&f.send(touch(0, Move, [72.0, 200.0], 20))).is_empty());
            assert_eq!(dismissals(&f), 0, "cancel={cancel}: motion past slop keeps drawer open before terminal");
            assert!(content(&f.send(touch(0, if cancel { Cancel } else { Up }, [72.0, 200.0], 30))).is_empty());
            assert_eq!(dismissals(&f), usize::from(!cancel), "cancel={cancel}: slop resolution dismisses only at Up");
        }

        for (label, down_pos, late_chord) in [
            ("edge_declined_move", [48.0, 434.0], false),
            ("edge_late_chord_resolution", [48.0, 434.0], true),
            ("dismiss_late_chord_resolution", [48.0, 200.0], true),
        ] {
            for cancel in [false, true] {
                let mut f = RouterFixture::new();
                present(&f, true, true, true);
                assert!(content(&f.send(touch(0, Down, down_pos, 100))).is_empty());
                if late_chord {
                    assert!(content(&f.send(touch(1, Down, [220.0, 200.0], 700))).is_empty());
                    assert_eq!(dismissals(&f), 0, "{label} cancel={cancel}: late chord resolution keeps drawer open before lift");
                    let end = if cancel { Cancel } else { Up };
                    assert!(content(&f.send(touch(0, end, down_pos, 720))).is_empty());
                    assert_eq!(dismissals(&f), usize::from(!cancel), "{label} cancel={cancel}: first finger terminal commits iff Up");
                    assert!(content(&f.send(touch(1, end, [220.0, 200.0], 730))).is_empty());
                    assert_eq!(dismissals(&f), 0, "{label} cancel={cancel}: second finger terminal does not double-dismiss or dismiss on Cancel");
                } else {
                    assert!(content(&f.send(touch(0, Move, [76.0, 434.0], 120))).is_empty());
                    assert_eq!(dismissals(&f), 0, "{label} cancel={cancel}: declined edge keeps drawer open before lift");
                    assert!(content(&f.send(touch(0, if cancel { Cancel } else { Up }, [76.0, 434.0], 140))).is_empty());
                    assert_eq!(dismissals(&f), usize::from(!cancel), "{label} cancel={cancel}: declined edge dismisses only at Up");
                }
            }
        }

        for cancel in [false, true] {
            let mut f_touch = RouterFixture::new();
            present(&f_touch, false, false, false);
            assert_eq!(content(&f_touch.send(touch(0, Down, [48.0, 200.0], 10))).len(), 1);
            assert_eq!(dismissals(&f_touch), 0, "touch non-consuming Down reaches canvas without closing drawer");
            assert_eq!(content(&f_touch.send(touch(0, Move, [72.0, 200.0], 20))).len(), 1);
            assert_eq!(dismissals(&f_touch), 0, "touch non-consuming Move reaches canvas without closing drawer");
            let end_phase = if cancel { Cancel } else { Up };
            let end_touches = content(&f_touch.send(touch(0, end_phase, [72.0, 200.0], 30)));
            assert_eq!(end_touches.len(), 1);
            assert_eq!(end_touches[0].phase, end_phase);
            assert_eq!(dismissals(&f_touch), usize::from(!cancel), "touch non-consuming dismisses only at Up");

            let mut f_pen = RouterFixture::new();
            present(&f_pen, false, false, false);
            assert!(send_pen(&mut f_pen, 3, PenPhase::Down, [48.0, 200.0], 10).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            assert_eq!(dismissals(&f_pen), 0, "pen non-consuming Down reaches canvas without closing drawer");
            assert!(send_pen(&mut f_pen, 3, PenPhase::Move, [72.0, 200.0], 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            assert_eq!(dismissals(&f_pen), 0, "pen non-consuming Move reaches canvas without closing drawer");
            let pen_end = if cancel { PenPhase::Cancel } else { PenPhase::Up };
            assert!(send_pen(&mut f_pen, 3, pen_end, [72.0, 200.0], 30).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            assert_eq!(dismissals(&f_pen), usize::from(!cancel), "pen non-consuming dismisses only at Up");
        }
    }

    #[test]
    fn post_lift_corrections_from_ui_pen_tap_do_not_leak_to_content() {
        use content_input::{Estimate, PressButton};
        let mut f = RouterFixture::new();
        let mut pen = ContactNormalizer::new();
        let est = |token, more_expected| Some(Estimate { token: NonZeroU64::new(token).unwrap(), more_expected });
        let sample = |phase, position, time_ns, estimate| Sample {
            estimate,
            ..test_sample(phase, position, time_ns)
        };
        let contact = |batch| RouterInput::Contact(ContactInput {
            batch,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
        });
        let has_content = |actions: &[RouterAction]| actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. }));
        let ui_phases = |rx: &mpsc::Receiver<ShellUiMsg>| -> Vec<PointerPhase> {
            rx.try_iter().filter_map(|m| match m {
                ShellUiMsg::Pointer { phase, source: PointerSource::Pen { .. }, .. } => Some(phase),
                _ => None,
            }).collect()
        };

        let down = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Down, [120.0, 80.0], 10, est(1, true))]);
        let up = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Up, [120.0, 80.0], 20, est(2, true))]);
        assert!(!has_content(&f.send(contact(down))));
        assert!(!has_content(&f.send(contact(up))));
        assert_eq!(ui_phases(&f.ui_rx), vec![PointerPhase::Down, PointerPhase::Up]);

        let c1_partial = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [120.0, 80.0], 10, est(1, true))]);
        let c1_final = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [120.0, 80.0], 10, est(1, false))]);
        let c2_final = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Up, [120.0, 80.0], 20, est(2, false))]);
        assert!(!has_content(&f.send(contact(c1_partial))), "partial correction for UI tap must not leak after lift");
        assert!(!has_content(&f.send(contact(c1_final))), "final correction for UI tap must not leak after lift");
        assert!(!has_content(&f.send(contact(c2_final))), "lift correction for UI tap must not leak after lift");

        let mut regions = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE)
            .build()
            .with_surfaces(Arc::from([test_menu_surface(1, None)]), 8.0);
        regions.4 = Some(ctk_scene::PresentedMenu {
            generation: 1,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 10,
                outline: ctk_scene::PopupOutline::rectangular(Rect::new(300.0, 200.0, 120.0, 80.0)),
                rows: Arc::from([(0, Rect::new(300.0, 200.0, 120.0, 30.0))]),
            }]),
        });
        f.shared.ui.set_live_surfaces(regions.surfaces().iter().map(|s| s.id).collect());
        f.shared.ui.publish_presented_hits(1, regions);
        let dismiss_down = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Down, [600.0, 400.0], 40, est(3, true))]);
        let dismiss_up = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Up, [600.0, 400.0], 50, est(4, true))]);
        assert!(!has_content(&f.send(contact(dismiss_down))));
        assert!(!has_content(&f.send(contact(dismiss_up))));
        let c3 = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [600.0, 400.0], 40, est(3, false))]);
        let c4 = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Up, [600.0, 400.0], 50, est(4, false))]);
        assert!(!has_content(&f.send(contact(c3))), "post-lift correction for popup dismissal must not leak to content");
        assert!(!has_content(&f.send(contact(c4))), "post-lift correction for popup dismissal lift must not leak to content");
    }

    #[test]
    fn canvas_stroke_corrections_reach_content_even_during_later_ui_pen_capture() {
        use content_input::{Estimate, PressButton};
        let mut f = RouterFixture::new();
        let mut pen = ContactNormalizer::new();
        let est = |token, more_expected| Some(Estimate { token: NonZeroU64::new(token).unwrap(), more_expected });
        let sample = |phase, position, time_ns, estimate| Sample {
            estimate,
            ..test_sample(phase, position, time_ns)
        };
        let contact = |batch| RouterInput::Contact(ContactInput {
            batch,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
        });
        let has_content = |actions: &[RouterAction]| actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. }));

        let stroke_down = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Down, [600.0, 400.0], 10, est(10, true))]);
        let stroke_up = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Up, [620.0, 400.0], 20, None)]);
        assert!(has_content(&f.send(contact(stroke_down))));
        assert!(has_content(&f.send(contact(stroke_up))));

        let ui_down = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Down, [120.0, 80.0], 30, est(11, true))]);
        assert!(!has_content(&f.send(contact(ui_down))));

        let stroke_c1 = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [600.0, 400.0], 10, est(10, false))]);
        let stroke_c2 = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [600.0, 400.0], 10, est(10, false))]);
        let ui_c_during = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [120.0, 80.0], 30, est(11, false))]);
        assert!(has_content(&f.send(contact(stroke_c1))), "canvas correction must still reach content during a later UI capture");
        assert!(has_content(&f.send(contact(stroke_c2))), "repeated final correction for canvas token must still reach content");
        assert!(!has_content(&f.send(contact(ui_c_during))), "UI tap correction during capture must be consumed");

        let ui_up = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[sample(PenPhase::Up, [120.0, 80.0], 40, None)]);
        assert!(!has_content(&f.send(contact(ui_up))));
        let ui_c_after = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Correction, &[sample(PenPhase::Down, [120.0, 80.0], 30, est(11, false))]);
        assert!(!has_content(&f.send(contact(ui_c_after))), "UI tap correction after lift must stay consumed");
    }

    #[test]
    fn pinch_preserves_cancel_time_and_explicit_end_through_router() {
        let mut f = RouterFixture::new();
        f.shared.ui.publish_presented_hits(1, HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        let pinch = |phase, scale, time_ns, explicit_end| RouterInput::Pinch {
            phase,
            origin_logical: Some([400.0, 200.0]),
            delta_logical: [0.0, 0.0],
            scale_factor: 2.0,
            gesture_scale: scale,
            rotation_radians: 0.0,
            time_ns,
            explicit_end,
        };
        assert!(matches!(f.send(pinch(GesturePhase::Begin, Some(1.0), 100, true)).as_slice(), [
            RouterAction::ContentPinch { phase: GesturePhase::Begin, time_ns: 100, explicit_end: true, .. },
        ]));
        assert!(matches!(f.send(pinch(GesturePhase::Update, Some(0.6), 150, false)).as_slice(), [
            RouterAction::ContentPinch { phase: GesturePhase::Update, time_ns: 150, explicit_end: true, .. },
        ]));
        assert!(matches!(f.send(pinch(GesturePhase::Cancel, None, 180, false)).as_slice(), [
            RouterAction::ContentPinch { phase: GesturePhase::Cancel, scale: 0.6, time_ns: 180, explicit_end: true, .. },
        ]));
        assert!(f.send(pinch(GesturePhase::End, None, 190, true)).is_empty());

        assert_eq!(f.send(pinch(GesturePhase::Begin, Some(1.0), 200, true)).len(), 1);
        assert_eq!(f.send(pinch(GesturePhase::Update, Some(0.7), 240, true)).len(), 1);
        let blur = f.send(RouterInput::WindowFocus { focused: false, scale: 2.0, time: InputTimestamp::same(260) });
        assert!(blur.iter().any(|a| matches!(a,
            RouterAction::ContentPinch { phase: GesturePhase::Cancel, scale: 0.7, time_ns: 260, explicit_end: true, .. }
        )));
    }

    #[test]
    fn stale_geometry_swallows_all_new_presses_without_palm_cancel_and_admits_after_match() {
        use content_input::{Estimate, PressButton};
        use crate::state::{DisplayRotation, PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let mut f = RouterFixture::new();
        let ui_regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        let set_hits = |shared: &RuntimeCore, scene_seq: u64, generation: u64| {
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq,
                    regions: Arc::new(ui_regions.clone()),
                    geometry_generation: generation,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
        };
        let layout_with = |epoch: u64, rot: Option<DisplayRotation>| ShellLayout {
            geometry_epoch: epoch,
            display_id: 1,
            rotation: rot,
            size: SurfaceSize::Logical([800, 600]),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };
        f.router.store_layout(layout_with(1, Some(DisplayRotation::R0)), 5, |_| {});
        set_hits(&f.shared, 1, 1);

        let content_down = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 9, phase: PointerPhase::Down, position_logical: Some([500.0, 300.0]), press_grant: None, time: InputTimestamp::same(10) }],
        });
        assert!(content_down.iter().any(|a| matches!(a, RouterAction::ContentTouch(v) if v.len() == 1 && v[0].phase == PointerPhase::Down)));
        let pinned_gen1 = PinnedPresentation::pin(&f.shared);

        let unknown_android = layout_with(2, None);
        let mut unk_turn = Vec::new();
        f.router.store_layout(unknown_android, 11, |a| unk_turn.push(a));
        assert!(
            unk_turn.iter().any(|a| matches!(a, RouterAction::ContentTouch(v) if v.len() == 1 && v[0].phase == PointerPhase::Cancel && v[0].cancel_reason == TouchCancelReason::Turn)),
            "turn to unknown rotation must cancel active content touch with Turn",
        );
        let unk_touch = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(12) }],
        });
        assert!(unk_touch.is_empty() && f.ui_rx.try_iter().next().is_none(), "unknown Android rotation must swallow Down");
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(14) }],
        });

        f.router.store_layout(layout_with(3, Some(DisplayRotation::R90)), 18, |_| {});
        let mods = KeyModifiers::default();

        for (slot, use_pin) in [(2, false), (3, true)] {
            let down = RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(20) }],
            };
            let mut down_acts = Vec::new();
            f.router.handle_pinned(down, use_pin.then_some(pinned_gen1.snapshot()), |a| down_acts.push(a));
            assert!(down_acts.is_empty());
            assert!(f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot, phase: PointerPhase::Move, position_logical: Some([90.0, 90.0]), press_grant: None, time: InputTimestamp::same(25) }] }).is_empty());
            assert!(f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot, phase: PointerPhase::Up, position_logical: Some([90.0, 90.0]), press_grant: None, time: InputTimestamp::same(30) }] }).is_empty());
            assert!(f.ui_rx.try_iter().next().is_none(), "stale finger use_pin={use_pin} must reach neither UI nor canvas");
        }

        let mut pen = ContactNormalizer::new();
        let est = Some(Estimate { token: NonZeroU64::new(77).unwrap(), more_expected: true });
        let pen_in = |batch| RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: mods, press_grant: None });
        let p_down = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[Sample { estimate: est, ..test_sample(PenPhase::Down, [80.0, 80.0], 40) }]);
        let p_move = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [450.0, 200.0], 45)]);
        let p_pred = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Predicted, &[test_sample(PenPhase::Move, [460.0, 200.0], 46)]);
        let p_corr = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Correction, &[Sample { estimate: Some(Estimate { token: NonZeroU64::new(77).unwrap(), more_expected: false }), ..test_sample(PenPhase::Down, [80.0, 80.0], 40) }]);
        let p_up = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [460.0, 200.0], 50)]);
        for (label, batch) in [("Down", p_down), ("Move", p_move), ("Predicted", p_pred), ("Correction", p_corr), ("Up", p_up)] {
            let acts = f.send(pen_in(batch));
            assert!(acts.is_empty(), "stale pen {label} must not emit content or palm-cancel active touch: {acts:?}");
            assert!(f.ui_rx.try_iter().next().is_none(), "stale pen {label} must not emit UI");
        }
        assert!(
            f.send(RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot: 9, phase: PointerPhase::Move, position_logical: Some([510.0, 300.0]), press_grant: None, time: InputTimestamp::same(52) }],
            }).is_empty(),
            "slot 9 ended by turn must swallow later Move",
        );
        assert!(
            f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 9, phase: PointerPhase::Up, position_logical: Some([510.0, 300.0]), press_grant: None, time: InputTimestamp::same(54) }] }).is_empty(),
            "slot 9 ended by turn must swallow later Up",
        );

        assert!(f.send(RouterInput::PointerMove { buttons: None, position_logical: [80.0, 80.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(60) }).is_empty());
        assert!(f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(62) }).is_empty());
        assert!(f.send(RouterInput::PointerMove { buttons: None, position_logical: [450.0, 200.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(64) }).is_empty());
        assert!(f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(66) }).is_empty());
        assert!(f.send(RouterInput::Scroll { position_logical: Some([80.0, 80.0]), scale: 1.0, motion: ScrollMotion::wheel([0, -120]), modifiers: mods, time_ns: 68 }).is_empty());
        assert!(f.send(RouterInput::Pinch { phase: GesturePhase::Begin, origin_logical: Some([500.0, 300.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: 72, explicit_end: true }).is_empty());
        assert!(f.send(RouterInput::Pinch { phase: GesturePhase::End, origin_logical: Some([500.0, 300.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: 74, explicit_end: true }).is_empty());
        assert!(f.ui_rx.try_iter().next().is_none(), "stale mouse, wheel and pinch must emit zero UI");

        set_hits(&f.shared, 2, 3);
        let mut stale_pinned_after_gen2 = Vec::new();
        f.router.handle_pinned(
            RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(80) }],
            },
            Some(pinned_gen1.snapshot()),
            |a| stale_pinned_after_gen2.push(a),
        );
        drop(pinned_gen1);
        assert!(stale_pinned_after_gen2.is_empty() && f.ui_rx.try_iter().next().is_none(), "enqueue-pinned gen-1 Down drained after gen-2 accepts must still be swallowed");
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(82) }] });

        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 5, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(90) }] });
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 5, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(92) }] });
        let touch_phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect();
        assert_eq!(touch_phases, [PointerPhase::Down, PointerPhase::Up]);

        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [80.0, 80.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(94) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(96) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(98) });
        let mouse_phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect();
        assert_eq!(mouse_phases, [PointerPhase::Down, PointerPhase::Up]);

        let p2_down = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [80.0, 80.0], 100)]);
        let p2_up = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [80.0, 80.0], 102)]);
        let _ = f.send(pen_in(p2_down));
        let _ = f.send(pen_in(p2_up));
        let pen_phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect();
        assert_eq!(pen_phases, [PointerPhase::Down, PointerPhase::Up]);
    }

    #[test]
    fn orientation_change_cancels_active_ui_holds_and_pinch_while_resize_preserves_them() {
        use content_input::PressButton;
        use crate::state::{DisplayRotation, PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let make_layout = |epoch, display_id, rot, size| ShellLayout {
            geometry_epoch: epoch,
            display_id,
            rotation: Some(rot),
            size: SurfaceSize::Logical(size),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };
        let ui_phases = |rx: &mpsc::Receiver<ShellUiMsg>| -> Vec<PointerPhase> {
            rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect()
        };

        let mut f = RouterFixture::new();
        let regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        let set_hits = |shared: &RuntimeCore, seq, generation| {
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions.clone()), geometry_generation: generation, ..Default::default() },
                direct_scroll_targets: Vec::new(),
            });
        };
        let l1 = make_layout(1, 1, DisplayRotation::R0, [800, 600]);
        f.router.store_layout(l1.clone(), 5, |_| {});
        set_hits(&f.shared, 1, 1);

        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(10) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down]);
        let l_split = make_layout(2, 1, DisplayRotation::R0, [400, 600]);
        let mut split_actions = Vec::new();
        f.router.store_layout(l_split.clone(), 15, |a| split_actions.push(a));
        assert!(split_actions.is_empty() && ui_phases(&f.ui_rx).is_empty(), "split resize must not cancel active hold");
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(20) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Up], "button still fires across split resize");

        let l_desk = ShellLayout { geometry_epoch: 3, size: SurfaceSize::Logical([1000, 700]), configured: true, rotation: Some(DisplayRotation::R0), ..ShellLayout::default() };
        let l_desk2 = ShellLayout { geometry_epoch: 4, size: SurfaceSize::Logical([1200, 750]), configured: true, rotation: Some(DisplayRotation::R0), ..ShellLayout::default() };
        f.router.store_layout(l_desk, 25, |_| {});
        set_hits(&f.shared, 2, 3);
        let mods = KeyModifiers::default();
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [80.0, 80.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(30) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(32) });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down]);
        f.router.store_layout(l_desk2, 35, |_| {});
        assert!(ui_phases(&f.ui_rx).is_empty(), "desktop resize must not cancel active mouse hold");
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(40) });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Up]);

        let l_pre = make_layout(5, 1, DisplayRotation::R0, [800, 600]);
        f.router.store_layout(l_pre, 45, |_| {});
        set_hits(&f.shared, 3, 5);
        let _ = f.send(RouterInput::Pinch { phase: GesturePhase::Begin, origin_logical: Some([500.0, 300.0]), delta_logical: [0.0; 2], scale_factor: 1.0, gesture_scale: Some(1.0), rotation_radians: 0.0, time_ns: 50, explicit_end: true });
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(52) }] });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(54) });
        let mut pen = ContactNormalizer::new();
        let canvas_pen_down = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [500.0, 300.0], 56)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: canvas_pen_down, scale: 1.0, modifiers: mods, press_grant: None })).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let _ = f.ui_rx.try_iter().count();

        let l_180 = make_layout(6, 1, DisplayRotation::R180, [800, 600]);
        let mut turn_actions = Vec::new();
        f.router.store_layout(l_180, 60, |a| turn_actions.push(a));
        assert!(turn_actions.iter().any(|a| matches!(a, RouterAction::ContentPinch { phase: GesturePhase::Cancel, .. })), "180 turn must cancel active pinch");
        assert!(
            turn_actions.iter().any(|a| matches!(a, RouterAction::ContentEndHeldPens)),
            "180 turn must end active content pens via ContentEndHeldPens: {turn_actions:?}",
        );
        let cancelled = ui_phases(&f.ui_rx);
        assert!(cancelled.contains(&PointerPhase::Cancel), "180 turn must cancel held UI contacts: {cancelled:?}");

        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 2, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(64) }] });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(66) });
        assert!(ui_phases(&f.ui_rx).is_empty(), "held button Up after 180 turn must not fire");

        let canvas_pen_move = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [520.0, 310.0], 68)]);
        let canvas_pen_up = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [530.0, 320.0], 70)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: canvas_pen_move, scale: 1.0, modifiers: mods, press_grant: None })).is_empty(), "held pen Move after 180 turn must be swallowed");
        assert!(f.send(RouterInput::Contact(ContactInput { batch: canvas_pen_up, scale: 1.0, modifiers: mods, press_grant: None })).is_empty(), "held pen Up after 180 turn must be swallowed");

        set_hits(&f.shared, 4, 6);
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(80) }] });
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 3, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(82) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down, PointerPhase::Up], "next press after gen 6 accepts works");

        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(90) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down]);
        let l_scale = ShellLayout { geometry_epoch: 7, display_id: 1, rotation: Some(DisplayRotation::R180), size: SurfaceSize::Physical([800, 600]), scale: 2.0, configured: true, ..ShellLayout::default() };
        let stored_scale = f.router.store_layout(l_scale, 92, |_| {});
        assert_eq!(stored_scale.turned_at, 7, "scale change at same physical size raises turned_at");
        assert!(ui_phases(&f.ui_rx).is_empty(), "scale change must not cancel existing UI hold");
        let _ = f.send(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 5, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(94) }] });
        let _ = f.send(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 5, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(96) }] });
        assert!(ui_phases(&f.ui_rx).is_empty(), "new press after scale change must not use old hits");
        let _ = f.send(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 4, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(98) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Up], "held contact finishes across scale change");
        set_hits(&f.shared, 5, 7);
        let _ = f.send(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 6, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(100) }] });
        let _ = f.send(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 6, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(102) }] });
        assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down, PointerPhase::Up]);
    }

    #[test]
    fn keyboard_slide_one_behind_admits_all_presses_and_turn_still_delivers_drop() {
        use content_input::PressButton;
        use crate::services::{DataKinds, DropFeedback};
        use crate::state::{DisplayRotation, PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let mut f = RouterFixture::new();
        let regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        let set_hits = |shared: &RuntimeCore, seq, generation| {
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions.clone()), geometry_generation: generation, ..Default::default() },
                direct_scroll_targets: Vec::new(),
            });
        };
        let ui_phases = |rx: &mpsc::Receiver<ShellUiMsg>| -> Vec<PointerPhase> {
            rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect()
        };
        let mut prev = ShellLayout {
            geometry_epoch: 1,
            display_id: 1,
            rotation: Some(DisplayRotation::R0),
            size: SurfaceSize::Logical([800, 600]),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };
        f.router.store_layout(prev.clone(), 5, |_| {});
        set_hits(&f.shared, 1, 1);

        let mods = KeyModifiers::default();
        let mut pen = ContactNormalizer::new();
        for step in 1u64..=10 {
            let epoch = step + 1;
            let mut next = prev.clone();
            next.geometry_epoch = epoch;
            next.insets.keyboard.bottom = (step * 24) as f32;
            f.router.store_layout(next.clone(), step * 100, |_| {});
            set_hits(&f.shared, epoch, epoch - 1);
            prev = next;

            let t = step * 100 + 10;
            let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: step as i32, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(t) }] });
            let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: step as i32, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(t + 2) }] });
            assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down, PointerPhase::Up], "step {step}: finger tap during keyboard slide must fire");

            let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [80.0, 80.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(t + 4) });
            let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 6) });
            let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 8) });
            assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down, PointerPhase::Up], "step {step}: mouse click during keyboard slide must fire");

            let p_down = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [80.0, 80.0], t + 10)]);
            let p_up = test_batch_with(&mut pen, 5, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [80.0, 80.0], t + 12)]);
            let _ = f.send(RouterInput::Contact(ContactInput { batch: p_down, scale: 1.0, modifiers: mods, press_grant: None }));
            let _ = f.send(RouterInput::Contact(ContactInput { batch: p_up, scale: 1.0, modifiers: mods, press_grant: None }));
            assert_eq!(ui_phases(&f.ui_rx), [PointerPhase::Down, PointerPhase::Up], "step {step}: pen tap during keyboard slide must fire");
        }

        let mut turned = prev.clone();
        turned.geometry_epoch = 12;
        turned.rotation = Some(DisplayRotation::R90);
        let stored_turn = f.router.store_layout(turned.clone(), 2000, |_| {});
        assert_eq!(stored_turn.turned_at, 12, "keyboard slide running into turn must raise bound to 12");
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 20, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(2002) }] });
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 20, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(2004) }] });
        assert!(ui_phases(&f.ui_rx).is_empty(), "pre-turn hits (10) must be swallowed after turn at 12");

        let mut aba = turned;
        aba.geometry_epoch = 13;
        aba.rotation = Some(DisplayRotation::R0);
        let stored_aba = f.router.store_layout(aba, 2006, |_| {});
        assert_eq!(stored_aba.turned_at, 13, "A->B->A before accepted frame raises bound to 13");
        set_hits(&f.shared, 12, 12);
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 21, phase: PointerPhase::Down, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(2008) }] });
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 21, phase: PointerPhase::Up, position_logical: Some([80.0, 80.0]), press_grant: None, time: InputTimestamp::same(2009) }] });
        assert!(ui_phases(&f.ui_rx).is_empty(), "intermediate gen 12 hits must be swallowed under A->B->A bound 13");

        let _ = f.send(RouterInput::Drop(DropInput {
            phase: DropPhase::Drop,
            position_logical: [80.0, 80.0],
            kinds: DataKinds::FILES,
            payload: None,
            feedback: DropFeedback::default(),
            time_ns: 2010,
        }));
        assert!(
            f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Drop { input, .. } if input.phase == DropPhase::Drop)),
            "file dropped during a turn must be delivered"
        );
    }

    #[test]
    fn turn_ends_all_content_contacts_swallows_until_up_and_cancel_uses_last_accepted_position() {
        use content_input::PressButton;
        use crate::state::{DisplayRotation, PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let layout = |epoch, rot, size| ShellLayout {
            geometry_epoch: epoch,
            display_id: 1,
            rotation: Some(rot),
            size: SurfaceSize::Logical(size),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };
        let mut f = RouterFixture::new();
        let regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        let set_hits = |shared: &RuntimeCore, seq, generation| {
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions.clone()), geometry_generation: generation, ..Default::default() },
                direct_scroll_targets: Vec::new(),
            });
        };
        f.router.store_layout(layout(1, DisplayRotation::R0, [1080, 2280]), 1, |_| {});
        set_hits(&f.shared, 1, 1);

        let mods = KeyModifiers::default();
        let mut pen = ContactNormalizer::new();
        let p_down = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [500.0, 1017.0], 10)]);
        let p_move = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, [556.0, 1017.0], 20)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: p_down, scale: 1.0, modifiers: mods, press_grant: None })).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(f.send(RouterInput::Contact(ContactInput { batch: p_move, scale: 1.0, modifiers: mods, press_grant: None })).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

        let mut turn_actions = Vec::new();
        f.router.store_layout(layout(2, DisplayRotation::R270, [2280, 1080]), 30, |a| turn_actions.push(a));
        assert!(
            turn_actions.iter().any(|a| matches!(a, RouterAction::ContentEndHeldPens)),
            "turn must end held content pen contacts via ContentEndHeldPens: {turn_actions:?}",
        );

        for (step, pos) in [(40, [63.0, 556.0]), (50, [64.0, 557.0]), (60, [65.0, 558.0])] {
            let stale = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Move, pos, step)]);
            assert!(
                f.send(RouterInput::Contact(ContactInput { batch: stale, scale: 1.0, modifiers: mods, press_grant: None })).is_empty(),
                "post-turn Move #{step} must reach nothing",
            );
        }
        let stale_up = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [66.0, 559.0], 70)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: stale_up, scale: 1.0, modifiers: mods, press_grant: None })).is_empty(), "post-turn Up must reach nothing");

        set_hits(&f.shared, 2, 2);
        let next_down = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [400.0, 400.0], 80)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: next_down, scale: 1.0, modifiers: mods, press_grant: None })).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let next_up = test_batch_with(&mut pen, 8, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [420.0, 400.0], 90)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: next_up, scale: 1.0, modifiers: mods, press_grant: None })).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [500.0, 500.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(100) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(102) });
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [540.0, 520.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(104) });
        let mut mouse_turn = Vec::new();
        f.router.store_layout(layout(3, DisplayRotation::R90, [2280, 1080]), 110, |a| mouse_turn.push(a));
        assert!(
            mouse_turn.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Cancel, position_physical, .. } if *position_physical == [540.0, 520.0])),
            "turn must cancel held content mouse button at last accepted position: {mouse_turn:?}",
        );
        assert!(f.send(RouterInput::PointerMove { buttons: None, position_logical: [900.0, 900.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(114) }).is_empty());
        assert!(f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(118) }).is_empty());

        set_hits(&f.shared, 3, 3);
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![
                TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([400.0, 500.0]), press_grant: None, time: InputTimestamp::same(130) },
                TouchInput { slot: 2, phase: PointerPhase::Down, position_logical: Some([600.0, 500.0]), press_grant: None, time: InputTimestamp::same(130) },
            ],
        });
        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![
                TouchInput { slot: 1, phase: PointerPhase::Move, position_logical: Some([430.0, 520.0]), press_grant: None, time: InputTimestamp::same(136) },
                TouchInput { slot: 2, phase: PointerPhase::Move, position_logical: Some([630.0, 520.0]), press_grant: None, time: InputTimestamp::same(136) },
            ],
        });
        let mut pan_turn = Vec::new();
        f.router.store_layout(layout(4, DisplayRotation::R0, [1080, 2280]), 140, |a| pan_turn.push(a));
        let pan_cancels: Vec<_> = pan_turn.iter().flat_map(|a| match a {
            RouterAction::ContentTouch(v) => v.clone(),
            _ => Vec::new(),
        }).collect();
        assert_eq!(pan_cancels.len(), 2, "turn must cancel both content pan touches: {pan_cancels:?}");
        assert!(pan_cancels.iter().all(|c| c.phase == PointerPhase::Cancel && c.cancel_reason == TouchCancelReason::Turn));
        assert!(f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![
                TouchInput { slot: 1, phase: PointerPhase::Move, position_logical: Some([900.0, 900.0]), press_grant: None, time: InputTimestamp::same(146) },
                TouchInput { slot: 2, phase: PointerPhase::Up, position_logical: Some([920.0, 900.0]), press_grant: None, time: InputTimestamp::same(148) },
            ],
        }).is_empty());
        assert!(f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([900.0, 900.0]), press_grant: None, time: InputTimestamp::same(150) }],
        }).is_empty());

        set_hits(&f.shared, 4, 4);
        let _ = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 9, phase: PointerPhase::Down, position_logical: Some([809.0, 1101.0]), press_grant: None, time: InputTimestamp::same(160) }] });
        let touch_cancel = f.send(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 9, phase: PointerPhase::Cancel, position_logical: Some([791.0, 1459.0]), press_grant: None, time: InputTimestamp::same(168) }] });
        let tc = content(&touch_cancel);
        assert_eq!(tc.len(), 1);
        assert_eq!((tc[0].phase, tc[0].position_physical), (PointerPhase::Cancel, [809.0, 1101.0]), "touch Cancel must use last accepted position");
    }

    #[test]
    fn pass_through_dismiss_carries_pressed_scene_ids_on_mouse_touch_and_pen_down() {
        use content_input::PressButton;
        use crate::state::{PresentedHitSnapshot, SampledPresentation};

        let mut f = RouterFixture::new();
        let ids_a = vec![ctk_scene::SurfaceId::session(11), ctk_scene::SurfaceId::session(12)];
        let ids_b = vec![ctk_scene::SurfaceId::session(22)];
        let install = |shared: &RuntimeCore, seq: u64, ids: Vec<ctk_scene::SurfaceId>| {
            let entries: Arc<[ctk_scene::SurfaceEntry]> = ids
                .into_iter()
                .rev()
                .map(|id| ctk_scene::SurfaceEntry::new(id, ctk_scene::SurfacePreset::AtPress))
                .collect();
            let regions = ctk_scene::HitTestRegions::default().with_surfaces(entries, 8.0);
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions), geometry_generation: 1, ..Default::default() },
                direct_scroll_targets: Vec::new(),
            });
        };
        install(&f.shared, 1, ids_a.clone());

        let mods = KeyModifiers::default();
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [400.0, 400.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(10) });
        let down = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(12) });
        let mouse_down_ids = down.iter().find_map(|a| match a {
            RouterAction::ContentPointer { phase: PointerPhase::Down, dismiss_surfaces, .. } => Some(dismiss_surfaces.to_vec()),
            _ => None,
        });
        assert_eq!(mouse_down_ids, Some(ids_a.clone()));
        install(&f.shared, 2, ids_b.clone());
        let up = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(16) });
        let mouse_up_ids = up.iter().find_map(|a| match a {
            RouterAction::ContentPointer { phase: PointerPhase::Up, dismiss_surfaces, .. } => Some(dismiss_surfaces.to_vec()),
            _ => None,
        });
        assert_eq!(mouse_up_ids, Some(Vec::new()));

        install(&f.shared, 3, ids_a.clone());
        let t_down = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Down, position_logical: Some([420.0, 420.0]), press_grant: None, time: InputTimestamp::same(20) }],
        });
        assert_eq!(content(&t_down)[0].dismiss_surfaces.as_ref(), ids_a.as_slice());
        install(&f.shared, 4, ids_b.clone());
        let t_up = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: PointerPhase::Up, position_logical: Some([420.0, 420.0]), press_grant: None, time: InputTimestamp::same(24) }],
        });
        assert!(content(&t_up)[0].dismiss_surfaces.is_empty());

        install(&f.shared, 6, ids_a.clone());
        let mut pen = ContactNormalizer::new();
        let p_down = test_batch_with(&mut pen, 9, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [440.0, 440.0], 40)]);
        let pen_actions = f.send(RouterInput::Contact(ContactInput { batch: p_down, scale: 1.0, modifiers: mods, press_grant: None }));
        let pen_down_ids = pen_actions.iter().find_map(|a| match a {
            RouterAction::ContentContact { dismiss_surfaces, .. } => Some(dismiss_surfaces.to_vec()),
            _ => None,
        });
        assert_eq!(pen_down_ids, Some(ids_a));
        install(&f.shared, 7, ids_b);
        let p_up = test_batch_with(&mut pen, 9, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [445.0, 445.0], 46)]);
        let pen_up_actions = f.send(RouterInput::Contact(ContactInput { batch: p_up, scale: 1.0, modifiers: mods, press_grant: None }));
        let pen_up_ids = pen_up_actions.iter().find_map(|a| match a {
            RouterAction::ContentContact { dismiss_surfaces, .. } => Some(dismiss_surfaces.to_vec()),
            _ => None,
        });
        assert_eq!(pen_up_ids, Some(Vec::new()));
    }

    #[test]
    fn pen_hover_and_lift_ignore_mouse_only_regions() {
        use content_input::PressButton;
        use crate::state::{PresentedHitSnapshot, SampledPresentation};

        let mut f = RouterFixture::new();
        let mut b = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let id = b.push(Rect::new(100.0, 100.0, 40.0, 200.0), true, None);
        b.set_pointer_filter(id, ctk_scene::HitPointerFilter::MouseOnly);
        let _ = f.shared.ui.install_presented(SampledPresentation {
            snapshot: PresentedHitSnapshot { scene_seq: 1, regions: Arc::new(b.build()), geometry_generation: 1, ..Default::default() },
            direct_scroll_targets: Vec::new(),
        });

        let mut pen = ContactNormalizer::new();
        let hover = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Hover, [120.0, 150.0], 1)]);
        let actions = f.send(RouterInput::Contact(ContactInput { batch: hover, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(
            actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })),
            "pen hover over mouse-only scrollbar must stay on content: {actions:?}",
        );
        assert!(
            !f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::PointerHover { position_logical: Some(_), .. })),
            "pen hover over mouse-only region must not report chrome hover",
        );

        let down = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Down, [120.0, 150.0], 2)]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch: down, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        let _ = f.ui_rx.try_iter().count();
        let up = test_batch_with(&mut pen, 7, PressButton::Primary, BatchKind::Real, &[test_sample(PenPhase::Up, [120.0, 150.0], 3)]);
        let _ = f.send(RouterInput::Contact(ContactInput { batch: up, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }));
        assert!(
            !f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::PointerHover { position_logical: Some(_), .. })),
            "pen Up over mouse-only region must not mark pen over chrome",
        );
    }

    #[test]
    fn router_carries_popup_shielding_and_retained_parents_and_swallows_blocked_right_click() {
        use ctk_scene::{HitRegionBuilder, PopupPressState, SteerKey, SteerKeys, SurfaceEntry, SurfaceId, SurfacePreset};

        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();
        let drawer = SurfaceId::session(10);
        let opacity = SurfaceId::popover(20);
        let preview = SurfaceId::popover(21);
        let modal = SurfaceId::popover(22);
        let preview_key = SteerKey::hashed(7, b"preview-opener");

        let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        b.push(Rect::new(20.0, 20.0, 80.0, 40.0), true, None);
        let opener_r = b.push(Rect::new(140.0, 20.0, 80.0, 40.0), true, None);
        b.set_steer(opener_r, Some(preview_key));
        let regions = b.build().with_surfaces(
            Arc::from([
                SurfaceEntry::new(drawer, SurfacePreset::BlocksMouseAndFinger),
                SurfaceEntry::new(opacity, SurfacePreset::POPUP_PASS_THROUGH).with_parent(drawer),
            ]),
            8.0,
        );
        f.shared.ui.publish_presented_hits(1, regions);

        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [40.0, 35.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(1) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(2) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(3) });
        let msgs1: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs1.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [opacity])));
        assert!(msgs1.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, popup_state, .. } if popup_state.shielded)));

        f.shared.ui.set_live_surfaces(vec![drawer]);
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(4) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(5) });
        let msgs2: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!msgs2.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. })));
        assert!(msgs2.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, popup_state, .. } if !popup_state.shielded)));

        let mut b2 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let op2 = b2.push(Rect::new(140.0, 20.0, 80.0, 40.0), true, None);
        b2.set_steer(op2, Some(preview_key));
        let regions2 = b2.build().with_surfaces(
            Arc::from([
                SurfaceEntry::new(drawer, SurfacePreset::BlocksMouseAndFinger),
                SurfaceEntry::new(preview, SurfacePreset::POPUP_PREVIEW).with_parent(drawer).with_steered_by(SteerKeys::one(preview_key)),
            ]),
            8.0,
        );
        f.shared.ui.publish_presented_hits(2, regions2);
        f.shared.ui.set_live_surfaces(vec![drawer, preview]);
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [160.0, 35.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(10) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(11) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(12) });
        let msgs3: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs3.iter().any(|m| matches!(
            m,
            ShellUiMsg::Pointer { phase: PointerPhase::Down, popup_state, .. }
                if !popup_state.shielded && popup_state.retired().is_empty() && popup_state.closed_down().is_empty()
        )));

        let mut b3 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        b3.push(Rect::new(20.0, 20.0, 80.0, 40.0), true, None);
        let regions3 = b3.build().with_surfaces(
            Arc::from([SurfaceEntry::new(modal, SurfacePreset::POPUP_MODAL)]),
            8.0,
        );
        f.shared.ui.publish_presented_hits(3, regions3);
        f.shared.ui.set_live_surfaces(vec![modal]);
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [40.0, 35.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(20) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Secondary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(21) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Secondary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(22) });
        let msgs4: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs4.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [modal])));
        assert!(!msgs4.iter().any(|m| matches!(m, ShellUiMsg::Pointer { .. } | ShellUiMsg::PointerSecondary { .. })));
        let _ = PopupPressState::NONE;
    }

    #[test]
    fn refused_popup_unretires_while_confirmed_popup_stays_retired_until_gone() {
        use ctk_scene::{HitPointerKind, SurfaceEntry, SurfaceId, SurfacePreset};
        let mut f = RouterFixture::new();
        let mods = KeyModifiers::default();
        let pop = SurfaceId::popover(77);
        let make_regions = |with_pop: bool| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            if with_pop {
                let idx = b.push(Rect::new(100.0, 100.0, 120.0, 80.0), true, None);
                b.set_surface(idx, Some(pop));
            }
            let entries: Vec<_> = with_pop.then(|| SurfaceEntry::new(pop, SurfacePreset::POPUP_MODAL)).into_iter().collect();
            b.build().with_surfaces(Arc::from(entries), 8.0)
        };
        f.shared.ui.publish_presented_hits(1, make_regions(true));
        f.shared.ui.set_live_surfaces(vec![pop]);
        assert!(f.router.hits_ui([140.0, 130.0], HitPointerKind::Mouse));

        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [20.0, 20.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(1) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(2) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(3) });
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [pop])));
        assert!(!f.router.has_consuming_popup(), "sent close stops blocking immediately while UI handles it");
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [140.0, 130.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(4) });
        let _ = f.ui_rx.try_iter().count();
        let queued = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(5) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(6) });
        assert!(queued.is_empty() && f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })), "sampled body press while still live stays routed for UI admission check");

        f.shared.ui.set_live_surfaces(vec![pop]);
        assert!(f.router.has_consuming_popup(), "refused close restores popup blocking on UI publish");
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [140.0, 130.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(7) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(8) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(9) });
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })), "refused close keeps popup UI routing");

        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [20.0, 20.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(10) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(11) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(12) });
        assert!(f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [pop])));
        f.shared.ui.set_live_surfaces(Vec::new());
        f.shared.ui.publish_presented_hits(2, make_regions(true));
        assert!(!f.router.has_consuming_popup(), "closed popup stays inactive across stale frame");
        let _ = f.send(RouterInput::PointerMove { buttons: None, position_logical: [140.0, 130.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(13) });
        let _ = f.ui_rx.try_iter().count();
        let swallowed = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(14) });
        let _ = f.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(15) });
        assert!(swallowed.is_empty() && !f.ui_rx.try_iter().any(|m| !matches!(m, ShellUiMsg::PointerHover { .. })), "press on closed popup in stale frame is swallowed without control or canvas action");
        assert!(f.router.try_secondary_click(PointerSource::Pen { tool_id: 9 }, Some([140.0, 130.0]), mods, 16, |_| {}) && f.ui_rx.try_iter().next().is_none(), "standalone secondary click on closed popup is consumed with no dismissal");

        f.shared.ui.publish_presented_hits(3, make_regions(false));
        f.shared.ui.set_live_surfaces(vec![pop]);
        f.shared.ui.publish_presented_hits(4, make_regions(true));
        assert!(f.router.has_consuming_popup(), "once live again, popup blocks again");
    }

    #[test]
    fn waiting_finger_joins_pinch_iff_every_blocking_surface_stays_same_across_presets_and_popups() {
        use ctk_scene::{HitRegionBuilder, SurfaceEntry, SurfaceId, SurfacePreset};

        #[derive(Clone, Copy, Debug)]
        enum MidChange {
            Stays,
            PopupClosesOnly,
            Closes,
            Replaced,
        }

        let ord_id = SurfaceId::session(1);
        let child_id = SurfaceId::session(2);
        let replacement_id = SurfaceId::session(99);
        let pop_id = SurfaceId::popover(50);

        let ord_cases: &[(&str, Vec<SurfaceEntry>, SurfaceId)] = &[
            ("blocks_mouse_and_finger", vec![SurfaceEntry::new(ord_id, SurfacePreset::BlocksMouseAndFinger)], ord_id),
            ("blocks_all", vec![SurfaceEntry::new(ord_id, SurfacePreset::BlocksAll)], ord_id),
            ("pen_at_press", vec![SurfaceEntry::new(ord_id, SurfacePreset::PenAtPress)], ord_id),
            (
                "zen_parent_with_blocking_child",
                vec![
                    SurfaceEntry::new(ord_id, SurfacePreset::AtPress),
                    SurfaceEntry::new(child_id, SurfacePreset::BlocksMouseAndFinger).with_parent(ord_id),
                ],
                child_id,
            ),
        ];
        let popup_presets: &[Option<SurfacePreset>] = &[
            None,
            Some(SurfacePreset::POPUP_PASS_THROUGH),
            Some(SurfacePreset::POPUP_PREVIEW),
            Some(SurfacePreset::POPUP_MODAL),
            Some(SurfacePreset::POPUP_MENU),
        ];
        let make_regions = |entries: Vec<SurfaceEntry>| {
            HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE)
                .build()
                .with_surfaces(Arc::from(entries), 8.0)
        };

        for (label, base, blocker_id) in ord_cases {
            let blocker_preset = base.iter().find(|e| e.id == *blocker_id).unwrap().preset;
            let parent_at_press = base.iter().any(|e| e.id != *blocker_id && e.preset == SurfacePreset::AtPress);
            for &popup in popup_presets {
                let attach_modes: &[Option<SurfaceId>] = if popup.is_some() { &[None, Some(*blocker_id)] } else { &[None] };
                for &pop_parent in attach_modes {
                    let changes: &[MidChange] = if popup.is_some() {
                        &[MidChange::Stays, MidChange::PopupClosesOnly, MidChange::Closes, MidChange::Replaced]
                    } else {
                        &[MidChange::Stays, MidChange::Closes, MidChange::Replaced]
                    };
                    for &change in changes {
                        let mut initial = base.clone();
                        if let Some(p) = popup {
                            let mut pe = SurfaceEntry::new(pop_id, p);
                            pe.parent = pop_parent;
                            initial.push(pe);
                        }

                        let updated = match change {
                            MidChange::Stays => initial.clone(),
                            MidChange::PopupClosesOnly => base.clone(),
                            MidChange::Closes => Vec::new(),
                            MidChange::Replaced => vec![SurfaceEntry::new(replacement_id, blocker_preset)],
                        };

                        let mut f = RouterFixture::new();
                        f.shared.ui.publish_presented_hits(1, make_regions(initial));

                        let down1 = f.send(RouterInput::Touch {
                            scale: 1.0,
                            contacts: vec![TouchInput {
                                slot: 1,
                                phase: PointerPhase::Down,
                                position_logical: Some([120.0, 200.0]),
                                press_grant: None,
                                time: InputTimestamp::same(10_000_000),
                            }],
                        });
                        assert!(down1.is_empty(), "{label} popup={popup:?} {change:?}: finger 1 waits on blocking surface");

                        f.shared.ui.publish_presented_hits(2, make_regions(updated.clone()));

                        let down2 = f.send(RouterInput::Touch {
                            scale: 1.0,
                            contacts: vec![TouchInput {
                                slot: 2,
                                phase: PointerPhase::Down,
                                position_logical: Some([260.0, 200.0]),
                                press_grant: None,
                                time: InputTimestamp::same(60_000_000),
                            }],
                        });

                        let popup_blocks_touch = popup.is_some_and(|p| p.blocks_canvas(ctk_scene::HitPointerKind::Touch));
                        let shielded = popup.is_some_and(SurfacePreset::shields_below);
                        let blocker_closed_on_down = parent_at_press && !shielded;
                        let blocker_survives_down = !blocker_closed_on_down;
                        let blocker_still_same = updated.iter().any(|e| e.id == *blocker_id);
                        let expected_join = !popup_blocks_touch && (!blocker_survives_down || blocker_still_same);

                        let joined_ids: Vec<(u64, bool)> = down2
                            .iter()
                            .flat_map(|action| match action {
                                RouterAction::ContentTouch(touches) => touches.iter().map(|t| (t.id, t.navigation_only)).collect::<Vec<_>>(),
                                _ => Vec::new(),
                            })
                            .collect();
                        let finger1_joined = joined_ids.iter().any(|&(id, nav)| id == 1 && nav);
                        assert_eq!(
                            finger1_joined,
                            expected_join,
                            "{label} popup={popup:?} parent={pop_parent:?} {change:?}: finger1_joined={finger1_joined} expected={expected_join} emitted={joined_ids:?}",
                        );
                    }
                }
            }
        }

        let mut f = RouterFixture::new();
        let initial = vec![
            SurfaceEntry::new(ord_id, SurfacePreset::BlocksMouseAndFinger),
            SurfaceEntry::new(pop_id, SurfacePreset::POPUP_PASS_THROUGH).with_parent(ord_id),
        ];
        f.shared.ui.publish_presented_hits(1, make_regions(initial));
        f.shared.ui.set_live_surfaces(vec![ord_id, pop_id]);
        let down1 = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([120.0, 200.0]),
                press_grant: None,
                time: InputTimestamp::same(10_000_000),
            }],
        });
        assert!(down1.is_empty());
        f.shared.ui.set_live_surfaces(vec![replacement_id]);
        let down2 = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2,
                phase: PointerPhase::Down,
                position_logical: Some([260.0, 200.0]),
                press_grant: None,
                time: InputTimestamp::same(60_000_000),
            }],
        });
        let joined = down2.iter().any(|action| match action {
            RouterAction::ContentTouch(touches) => touches.iter().any(|t| t.id == 1 && t.navigation_only),
            _ => false,
        });
        assert!(!joined, "replacement in live list before presentation must discard waiting finger");
    }

    #[test]
    fn two_fingers_lifted_in_turn_ask_for_the_same_close_after_ui_handles_first() {
        let mut f = RouterFixture::new();
        let col = ctk_scene::SurfaceId::session(501);
        let entry = ctk_scene::SurfaceEntry::new(col, ctk_scene::SurfacePreset::BlocksMouseAndFinger);
        let regions = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE)
            .build()
            .with_surfaces(Arc::from([entry]), 10.0);
        f.shared.ui.publish_presented_hits(1, regions);
        f.shared.ui.set_live_surfaces(vec![col]);

        assert!(f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([120.0, 200.0]),
                press_grant: None, time: InputTimestamp::same(10_000_000),
            }],
        }).is_empty());
        assert!(f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Down, position_logical: Some([240.0, 200.0]),
                press_grant: None, time: InputTimestamp::same(610_000_000),
            }],
        }).is_empty());

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase: PointerPhase::Up, position_logical: Some([120.0, 200.0]),
                press_grant: None, time: InputTimestamp::same(630_000_000),
            }],
        });
        let first_seq = f.ui_rx.try_iter().find_map(|m| match m {
            ShellUiMsg::SurfacesDismissed { ids, dismiss_seq, .. } if ids.as_ref() == [col] => Some(dismiss_seq),
            _ => None,
        }).expect("first finger lift requests close");

        f.shared.ui.publish_live_surfaces(Some(vec![col]), first_seq);

        let _ = f.send(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 2, phase: PointerPhase::Up, position_logical: Some([240.0, 200.0]),
                press_grant: None, time: InputTimestamp::same(660_000_000),
            }],
        });
        let second_seq = f.ui_rx.try_iter().find_map(|m| match m {
            ShellUiMsg::SurfacesDismissed { ids, dismiss_seq, .. } if ids.as_ref() == [col] => Some(dismiss_seq),
            _ => None,
        }).expect("second finger lift asks for the same close once UI handled first while surface still live");
        assert!(second_seq > first_seq);
    }

    fn send_fresh_pen(
        f: &mut RouterFixture,
        tool: u64,
        button: content_input::PressButton,
        samples: &[Sample],
    ) -> Vec<RouterAction> {
        let mut norm = ContactNormalizer::new();
        let batch = test_batch_with(&mut norm, tool, button, BatchKind::Real, samples);
        f.send(RouterInput::Contact(ContactInput {
            batch,
            scale: 1.0,
            modifiers: KeyModifiers::default(),
            press_grant: None,
        }))
    }

    #[test]
    fn repeated_pen_down_retires_ui_menu_and_canvas_contacts() {
        use content_input::PressButton;

        let mut f = RouterFixture::new();
        let mut norm_ui = ContactNormalizer::new();
        let ui_down = test_batch_with(&mut norm_ui, 7, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Down, [40.0, 32.0], 10_000_000)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: ui_down, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None })).is_empty());
        let ui_move = test_batch_with(&mut norm_ui, 7, PressButton::Secondary, BatchKind::Real, &[test_sample(PenPhase::Move, [100.0, 32.0], 15_000_000)]);
        assert!(f.send(RouterInput::Contact(ContactInput { batch: ui_move, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None })).is_empty());
        let _ = f.ui_rx.try_iter().count();

        let to_canvas = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [500.0, 300.0], 20_000_000)]);
        assert!(to_canvas.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let ui_msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(
            ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Pen { tool_id: 7 }, position_logical, .. } if *position_logical == [100.0, 32.0])),
            "second pen Down on canvas must cancel the prior UI drag at its last position",
        );
        assert!(
            ui_msgs.iter().any(|m| matches!(m, ShellUiMsg::PenButton { button: PressButton::Primary, canceled: true, .. })),
            "second pen Down on canvas with Primary must cancel the prior UI Secondary side button",
        );

        let a2 = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [540.0, 300.0], 30_000_000)]);
        let end_positions: Vec<_> = a2.iter().enumerate().filter_map(|(i, a)| matches!(a, RouterAction::ContentEndHeldPens).then_some(i)).collect();
        let contact_pos = a2.iter().position(|a| matches!(a, RouterAction::ContentContact { .. })).expect("replacement Down reaches canvas");
        assert_eq!(end_positions.len(), 1, "second pen Down while drawing must end the running stroke once: {a2:?}");
        assert!(end_positions[0] < contact_pos, "ContentEndHeldPens must precede replacement ContentContact");

        let a3 = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [50.0, 50.0], 40_000_000)]);
        assert_eq!(a3.iter().filter(|a| matches!(a, RouterAction::ContentEndHeldPens)).count(), 1, "second pen Down onto UI must end running canvas stroke once: {a3:?}");
        assert!(!a3.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

        let a4 = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [560.0, 300.0], 50_000_000)]);
        assert!(a4.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        f.publish_menu(5, Rect::new(100.0, 40.0, 120.0, 100.0), 11);
        let a5 = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [140.0, 80.0], 60_000_000)]);
        assert_eq!(a5.iter().filter(|a| matches!(a, RouterAction::ContentEndHeldPens)).count(), 1, "second pen Down onto Menu must end running canvas stroke once");
        let _ = f.ui_rx.try_iter().count();
        let a6 = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [400.0, 400.0], 70_000_000)]);
        assert!(a6.is_empty(), "outside menu Down dismisses instead of reaching canvas");
        assert!(
            f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::MenuGesture { generation: 5, gesture: PopupGesture::Touch { phase: PointerPhase::Cancel, source: PointerSource::Pen { tool_id: 7 }, .. }, .. })),
            "second pen Down while menu captured must cancel the menu contact",
        );
    }

    #[test]
    fn repeated_pen_down_while_hits_not_ready_retires_ui_and_canvas_contacts() {
        use content_input::PressButton;
        use crate::state::{DisplayRotation, PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let mut f = RouterFixture::new();
        let ui_regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        let set_hits = |shared: &RuntimeCore, scene_seq: u64, generation: u64| {
            let _ = shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq,
                    regions: Arc::new(ui_regions.clone()),
                    geometry_generation: generation,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
        };
        let layout_with = |epoch: u64, rot: Option<DisplayRotation>| ShellLayout {
            geometry_epoch: epoch,
            display_id: 1,
            rotation: rot,
            size: SurfaceSize::Logical([800, 600]),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };

        f.router.store_layout(layout_with(1, Some(DisplayRotation::R0)), 5, |_| {});
        set_hits(&f.shared, 1, 1);

        assert!(send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [50.0, 50.0], 10_000_000)]).is_empty());
        let _ = f.ui_rx.try_iter().count();
        f.shared.shell.layout.store(Arc::new(ShellLayout { turned_at: 2, ..layout_with(2, Some(DisplayRotation::R90)) }));
        let stale_ui = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [500.0, 300.0], 20_000_000)]);
        assert!(stale_ui.is_empty());
        assert!(
            f.ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Pen { tool_id: 7 }, .. })),
            "second pen Down while hits are not ready must cancel prior UI capture",
        );

        set_hits(&f.shared, 2, 2);
        let canvas_down = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [500.0, 300.0], 30_000_000)]);
        assert!(canvas_down.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        f.shared.shell.layout.store(Arc::new(ShellLayout { turned_at: 3, ..layout_with(3, Some(DisplayRotation::R180)) }));
        let stale_canvas = send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [520.0, 300.0], 40_000_000)]);
        assert_eq!(stale_canvas.iter().filter(|a| matches!(a, RouterAction::ContentEndHeldPens)).count(), 1, "second pen Down while hits not ready must end running canvas stroke once");
        assert!(!stale_canvas.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));

        set_hits(&f.shared, 3, 3);
        assert!(send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [50.0, 50.0], 50_000_000)]).is_empty());
        let _ = f.ui_rx.try_iter().count();
        assert!(send_fresh_pen(&mut f, 7, PressButton::Primary, &[test_sample(PenPhase::Down, [60.0, 60.0], 60_000_000)]).is_empty());
        let ui_phases: Vec<_> = f.ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, source: PointerSource::Pen { tool_id: 7 }, position_logical, .. } => Some((phase, position_logical)),
            _ => None,
        }).collect();
        assert_eq!(ui_phases, vec![(PointerPhase::Cancel, [50.0, 50.0]), (PointerPhase::Down, [60.0, 60.0])], "UI-to-UI repeated pen Down must cancel old press before delivering new Down");
    }

    #[test]
    fn marked_adjustment_pair_suppresses_popup_dismissal_while_menu_exclusive_and_stale_stay_guarded() {
        use crate::state::{PresentedHitSnapshot, SampledPresentation, ShellLayout, SurfaceSize};

        let popup_id = ctk_scene::SurfaceId::session(55);
        let build_regions = |include_popup: bool| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let outside_adj = b.push(Rect::new(20.0, 40.0, 200.0, 80.0), true, None);
            let _outside_unmarked = b.push(Rect::new(20.0, 140.0, 200.0, 80.0), true, None);
            let exclusive_rail = b.push(Rect::new(20.0, 240.0, 200.0, 80.0), true, None);
            b.set_exclusive_touch(exclusive_rail);
            let inside_adj = b.push(Rect::new(400.0, 40.0, 240.0, 200.0), true, None);
            if include_popup { b.set_surface(inside_adj, Some(popup_id)); }
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == outside_adj || r.id == inside_adj { r.live_adjustment = true; }
            }
            if include_popup {
                regions = regions.with_surfaces(Arc::from([ctk_scene::SurfaceEntry {
                    id: popup_id,
                    parent: None,
                    preset: ctk_scene::SurfacePreset::POPUP_PREVIEW,
                    steered_by: ctk_scene::SteerKeys::EMPTY,
                }]), 8.0);
            }
            regions
        };

        let mut f = RouterFixture::new();
        f.router.store_layout(ShellLayout { geometry_epoch: 1, size: SurfaceSize::Logical([800, 600]), scale: 1.0, configured: true, ..ShellLayout::default() }, 1, |_| {});
        let install = |f: &RouterFixture, seq: u64, generation: u64, regions: ctk_scene::HitTestRegions| {
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions), geometry_generation: generation, ..PresentedHitSnapshot::default() },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(vec![popup_id]);
        };
        install(&f, 1, 1, build_regions(true));
        let touch = |f: &mut RouterFixture, slot: i32, phase: PointerPhase, pos: [f32; 2], ms: u64| {
            f.router.dispatch(
                RouterInput::Touch {
                    contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ms * 1_000_000) }],
                    scale: 1.0,
                },
                None,
                |_| {},
            );
        };
        let has_dismiss = |msgs: &[ShellUiMsg]| msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&popup_id)));

        touch(&mut f, 1, PointerPhase::Down, [100.0, 80.0], 10);
        touch(&mut f, 2, PointerPhase::Down, [500.0, 120.0], 20);
        touch(&mut f, 1, PointerPhase::Up, [100.0, 80.0], 30);
        touch(&mut f, 2, PointerPhase::Up, [500.0, 120.0], 40);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!has_dismiss(&msgs), "outside->inside marked touch pair must suppress stored popup_up");

        touch(&mut f, 1, PointerPhase::Down, [500.0, 120.0], 50);
        install(&f, 2, 1, build_regions(true));
        touch(&mut f, 2, PointerPhase::Down, [100.0, 80.0], 60);
        touch(&mut f, 2, PointerPhase::Up, [100.0, 80.0], 70);
        touch(&mut f, 1, PointerPhase::Up, [500.0, 120.0], 80);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!has_dismiss(&msgs), "inside->outside marked touch pair across scene replacement must suppress popup dismissal");

        touch(&mut f, 1, PointerPhase::Down, [100.0, 80.0], 90);
        f.router.dispatch(RouterInput::PointerMove { position_logical: [500.0, 120.0], buttons: None, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(95_000_000) }, None, |_| {});
        f.router.dispatch(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(100_000_000) }, None, |_| {});
        touch(&mut f, 1, PointerPhase::Up, [100.0, 80.0], 110);
        f.router.dispatch(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(120_000_000) }, None, |_| {});
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!has_dismiss(&msgs), "touch+mouse marked pair must suppress popup dismissal");

        touch(&mut f, 1, PointerPhase::Down, [100.0, 280.0], 130);
        let _ = f.ui_rx.try_iter().count();
        touch(&mut f, 2, PointerPhase::Down, [100.0, 80.0], 140);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })), "exclusive rail must still swallow second touch");
        touch(&mut f, 2, PointerPhase::Up, [100.0, 80.0], 150);
        touch(&mut f, 1, PointerPhase::Up, [100.0, 280.0], 160);
        let _ = f.ui_rx.try_iter().count();

        install(&f, 3, 1, build_regions(true));
        touch(&mut f, 1, PointerPhase::Down, [100.0, 180.0], 170);
        touch(&mut f, 1, PointerPhase::Up, [100.0, 180.0], 180);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(has_dismiss(&msgs), "unmarked outside touch must still dismiss popup on Up");

        install(&f, 4, 1, build_regions(true));
        f.publish_menu(9, Rect::new(400.0, 40.0, 240.0, 200.0), 11);
        let menu_regions = f.shared.ui.presented_hits().regions.as_ref().clone();
        install(&f, 5, 1, menu_regions);
        f.shared.ui.set_live_surfaces(vec![popup_id, ctk_scene::SurfaceId::menu(9)]);
        let _ = f.ui_rx.try_iter().count();
        touch(&mut f, 1, PointerPhase::Down, [500.0, 120.0], 190);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::MenuGesture { generation: 9, .. })), "unmarked menu must still take priority over marked adjustment");
        touch(&mut f, 1, PointerPhase::Up, [500.0, 120.0], 200);
        let _ = f.ui_rx.try_iter().count();

        f.shared.shell.layout.store(Arc::new(ShellLayout { geometry_epoch: 2, turned_at: 2, size: SurfaceSize::Logical([800, 600]), scale: 1.0, configured: true, ..ShellLayout::default() }));
        touch(&mut f, 1, PointerPhase::Down, [100.0, 80.0], 210);
        let msgs: Vec<_> = f.ui_rx.try_iter().collect();
        assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })), "stale geometry must swallow marked adjustment press");
    }

    #[test]
    fn pen_on_paper_and_finger_on_control_both_orders_pins_popups_and_mid_line_rollback() {
        use crate::state::{PresentedHitSnapshot, PresentedPalm, SampledPresentation, ShellLayout, SurfaceSize};
        use ctk_scene::{SurfaceEntry, SurfaceId, SurfacePreset};

        let popup_id = SurfaceId::session(71);
        let pass_down_id = SurfaceId::session(72);
        let pass_up_id = SurfaceId::session(73);
        let block_id = SurfaceId::session(74);
        let build_regions = |surfaces: Vec<SurfaceEntry>| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let size_adj = b.push(Rect::new(20.0, 40.0, 120.0, 60.0), true, None);
            let strength_adj = b.push(Rect::new(20.0, 120.0, 120.0, 60.0), true, None);
            let in_zone_adj = b.push(Rect::new(500.0, 310.0, 120.0, 60.0), true, None);
            let _unmarked = b.push(Rect::new(20.0, 200.0, 120.0, 60.0), true, None);
            let exclusive_rail = b.push(Rect::new(20.0, 280.0, 120.0, 60.0), true, None);
            b.set_exclusive_touch(exclusive_rail);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == size_adj || r.id == strength_adj || r.id == in_zone_adj || r.id == exclusive_rail {
                    r.live_adjustment = true;
                }
            }
            regions.with_surfaces(Arc::from(surfaces), 8.0)
        };
        let make_fixture = |surfaces: Vec<SurfaceEntry>, ignore_fingers: bool| {
            let mut f = RouterFixture::new();
            f.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([800, 600]),
                scale: 1.0,
                configured: true,
                ..ShellLayout::default()
            }, 1, |_| {});
            let live: Vec<SurfaceId> = surfaces.iter().map(|s| s.id).collect();
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 1,
                    regions: Arc::new(build_regions(surfaces)),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(live);
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: ignore_fingers },
                pen_seen: true,
            });
            f
        };
        let ms = 1_000_000u64;
        let send_pen = |f: &mut RouterFixture, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = Sample {
                position: pos,
                pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 },
                tilt: [0.35, 0.0],
                twist: 0.0,
                distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
                time_ns: t_ms * ms,
                phase,
                estimate: None,
            };
            let norm = f.normalizers.entry(7).or_default();
            let batch = test_batch_with(norm, 7, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let send_touch = |f: &mut RouterFixture, slot: i32, phase: PointerPhase, pos: [f32; 2], t_ms: u64| {
            f.send(RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
            })
        };
        let drain_ui = |f: &mut RouterFixture| -> Vec<ShellUiMsg> {
            let msgs: Vec<_> = f.ui_rx.try_iter().collect();
            for m in &msgs {
                if let ShellUiMsg::Pointer { presentation: Some(p), .. } = m {
                    f.shared.ui.unpin_scene(p.scene_seq, 1);
                }
            }
            msgs
        };
        let has_dismiss = |msgs: &[ShellUiMsg]| msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. }));

        let pen_pos = [460.0, 300.0];
        let size_pos = [60.0, 70.0];
        let strength_pos = [60.0, 150.0];
        let in_zone_pos = [540.0, 340.0];
        let unmarked_pos = [60.0, 230.0];
        let exclusive_pos = [60.0, 310.0];
        let paper_pos = [300.0, 300.0];

        let mut f = make_fixture(vec![
            SurfaceEntry::new(popup_id, SurfacePreset::POPUP_PREVIEW),
            SurfaceEntry::new(pass_up_id, SurfacePreset::Passes),
        ], false);
        assert!(send_pen(&mut f, PenPhase::Down, pen_pos, 10).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(send_touch(&mut f, 1, PointerPhase::Down, size_pos, 20).is_empty());
        let msgs = drain_ui(&mut f);
        assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, palm, .. } if *palm == PalmTouch::WAIT_FOR_SLOP)));
        assert!(f.router.second_tap.interface_press.is_none(), "waiting pen-first touch must not arm second_tap");
        assert!(f.shared.ui.input_pins.lock().unwrap().is_empty(), "consumed presentation pin must be empty");

        assert!(send_touch(&mut f, 2, PointerPhase::Down, in_zone_pos, 25).is_empty());
        assert!(drain_ui(&mut f).is_empty());
        assert!(f.shared.ui.input_pins.lock().unwrap().is_empty(), "suppressed in-zone touch must release pin");
        assert!(send_touch(&mut f, 2, PointerPhase::Move, size_pos, 26).is_empty());
        assert!(drain_ui(&mut f).is_empty(), "anchored in-zone touch stays suppressed outside zone");
        assert!(send_touch(&mut f, 2, PointerPhase::Up, size_pos, 27).is_empty());

        for (slot, pos) in [(3, unmarked_pos), (4, paper_pos), (5, exclusive_pos)] {
            assert!(send_touch(&mut f, slot, PointerPhase::Down, pos, 30 + slot as u64).is_empty());
            assert!(drain_ui(&mut f).is_empty(), "slot {slot} at {pos:?} must be suppressed during pen stroke");
            assert!(f.shared.ui.input_pins.lock().unwrap().is_empty(), "slot {slot} must not leak pin");
            let _ = send_touch(&mut f, slot, PointerPhase::Up, pos, 35 + slot as u64);
        }

        f.shared.ui.set_palm(PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: true },
            pen_seen: true,
        });
        assert!(send_touch(&mut f, 6, PointerPhase::Down, strength_pos, 45).is_empty());
        assert!(drain_ui(&mut f).is_empty(), "ignore_fingers_on_controls must suppress pen-first adjustment");
        assert!(f.shared.ui.input_pins.lock().unwrap().is_empty());
        let _ = send_touch(&mut f, 6, PointerPhase::Up, strength_pos, 46);
        f.shared.ui.set_palm(PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
            pen_seen: true,
        });

        assert!(send_touch(&mut f, 1, PointerPhase::Down, [size_pos[0] + 4.0, size_pos[1]], 50).is_empty());
        let rep = drain_ui(&mut f);
        assert!(rep.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })), "slot replacement cancels prior touch");
        assert!(rep.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, palm, .. } if *palm == PalmTouch::WAIT_FOR_SLOP)), "slot replacement admits new touch");

        let _ = send_pen(&mut f, PenPhase::Up, pen_pos, 60);
        let _ = send_touch(&mut f, 1, PointerPhase::Up, [size_pos[0] + 4.0, size_pos[1]], 65);
        assert!(!has_dismiss(&drain_ui(&mut f)), "pen-first adjustment preserves nonblocking popup and deferred surface through both lifts");
        assert!(f.shared.ui.input_pins.lock().unwrap().is_empty());

        let mut f_ui = make_fixture(Vec::new(), false);
        assert!(send_pen(&mut f_ui, PenPhase::Down, unmarked_pos, 10).is_empty());
        let _ = drain_ui(&mut f_ui);
        assert!(send_touch(&mut f_ui, 1, PointerPhase::Down, strength_pos, 20).is_empty());
        assert!(drain_ui(&mut f_ui).is_empty(), "pen on unmarked UI must suppress finger on adjustment");
        assert!(f_ui.shared.ui.input_pins.lock().unwrap().is_empty());
        let _ = send_touch(&mut f_ui, 1, PointerPhase::Up, strength_pos, 25);
        let _ = send_pen(&mut f_ui, PenPhase::Up, unmarked_pos, 30);

        let mut f_blk = make_fixture(vec![SurfaceEntry::new(block_id, SurfacePreset::BlocksAll)], false);
        assert!(send_pen(&mut f_blk, PenPhase::Down, pen_pos, 10).is_empty());
        let _ = drain_ui(&mut f_blk);
        assert!(send_touch(&mut f_blk, 1, PointerPhase::Down, size_pos, 20).is_empty());
        assert!(drain_ui(&mut f_blk).is_empty(), "blocking pen plan must suppress finger on adjustment");
        assert!(f_blk.shared.ui.input_pins.lock().unwrap().is_empty());

        for jitter in [0.0f32, 3.0] {
            for pen_lifts_first in [true, false] {
                let mut f = make_fixture(Vec::new(), false);
                let _ = send_touch(&mut f, 1, PointerPhase::Down, size_pos, 10);
                if jitter > 0.0 {
                    let _ = send_touch(&mut f, 1, PointerPhase::Move, [size_pos[0] + jitter, size_pos[1]], 15);
                }
                let _ = drain_ui(&mut f);
                assert!(send_pen(&mut f, PenPhase::Down, pen_pos, 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
                let land_msgs = drain_ui(&mut f);
                assert!(!land_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })),
                    "jitter={jitter} pen_lifts_first={pen_lifts_first}: resting outside adjustment must survive pen landing without Cancel");
                let _ = send_touch(&mut f, 1, PointerPhase::Move, [size_pos[0] + 24.0, size_pos[1]], 25);
                let move_msgs = drain_ui(&mut f);
                assert_eq!(move_msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, .. })).count(), 1,
                    "jitter={jitter} pen_lifts_first={pen_lifts_first}: resting finger must deliver continuing Move");
                if pen_lifts_first {
                    let _ = send_pen(&mut f, PenPhase::Up, pen_pos, 30);
                    let _ = send_touch(&mut f, 1, PointerPhase::Up, [size_pos[0] + 24.0, size_pos[1]], 35);
                    let up_msgs = drain_ui(&mut f);
                    assert_eq!(up_msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, .. })).count(), 1,
                        "jitter={jitter} pen_lifts_first={pen_lifts_first}: continuing Up reaches UI");
                } else {
                    let _ = send_touch(&mut f, 1, PointerPhase::Up, [size_pos[0] + 24.0, size_pos[1]], 30);
                    let up_msgs = drain_ui(&mut f);
                    assert_eq!(up_msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, .. })).count(), 1,
                        "jitter={jitter} pen_lifts_first={pen_lifts_first}: continuing Up reaches UI");
                    let _ = send_pen(&mut f, PenPhase::Up, pen_pos, 35);
                }
            }
        }

        for pen_lifts_first in [true, false] {
            let mut f = make_fixture(vec![
                SurfaceEntry::new(popup_id, SurfacePreset::POPUP_PREVIEW),
                SurfaceEntry::new(pass_down_id, SurfacePreset::AtPress),
                SurfaceEntry::new(pass_up_id, SurfacePreset::Passes),
            ], false);
            let _ = send_touch(&mut f, 1, PointerPhase::Down, size_pos, 10);
            let _ = send_touch(&mut f, 1, PointerPhase::Move, [size_pos[0] + 14.0, size_pos[1]], 15);
            let _ = send_touch(&mut f, 1, PointerPhase::Move, size_pos, 18);
            let _ = drain_ui(&mut f);
            let pen_down = send_pen(&mut f, PenPhase::Down, pen_pos, 20);
            assert!(pen_down.iter().any(|a| matches!(a, RouterAction::ContentContact { dismiss_surfaces, .. } if dismiss_surfaces.is_empty())),
                "pen_lifts_first={pen_lifts_first}: surviving returning drag must preserve pass-through surface_down: {pen_down:?}");
            let after_land = drain_ui(&mut f);
            assert!(!after_land.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })), "returning drag must be spared");
            assert!(!has_dismiss(&after_land), "returning drag must preserve popup_down/surface_down");
            if pen_lifts_first {
                let _ = send_pen(&mut f, PenPhase::Up, pen_pos, 30);
                assert!(!has_dismiss(&drain_ui(&mut f)), "pen lift first must not dismiss popups/surfaces");
                let _ = send_touch(&mut f, 1, PointerPhase::Up, size_pos, 35);
                assert!(!has_dismiss(&drain_ui(&mut f)), "finger lift second must not dismiss popups/surfaces");
            } else {
                let _ = send_touch(&mut f, 1, PointerPhase::Up, size_pos, 30);
                assert!(!has_dismiss(&drain_ui(&mut f)), "finger lift first must not dismiss popups/surfaces");
                let _ = send_pen(&mut f, PenPhase::Up, pen_pos, 35);
                assert!(!has_dismiss(&drain_ui(&mut f)), "pen lift second must not dismiss popups/surfaces");
            }
        }

        let mut f_zone = make_fixture(Vec::new(), false);
        let _ = send_touch(&mut f_zone, 1, PointerPhase::Down, [in_zone_pos[0] - 20.0, in_zone_pos[1]], 10);
        let _ = send_touch(&mut f_zone, 1, PointerPhase::Move, in_zone_pos, 15);
        let _ = drain_ui(&mut f_zone);
        assert!(send_pen(&mut f_zone, PenPhase::Down, pen_pos, 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let zone_msgs = drain_ui(&mut f_zone);
        assert!(zone_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, palm, .. } if *palm == PalmTouch::ROLLBACK)),
            "moved in-zone adjustment must roll back on pen landing");

        let mut f_hov = make_fixture(Vec::new(), false);
        let _ = send_touch(&mut f_hov, 1, PointerPhase::Down, [in_zone_pos[0] - 20.0, in_zone_pos[1]], 10);
        let _ = send_touch(&mut f_hov, 1, PointerPhase::Move, in_zone_pos, 12);
        let _ = send_touch(&mut f_hov, 2, PointerPhase::Down, size_pos, 14);
        let _ = send_touch(&mut f_hov, 2, PointerPhase::Move, [size_pos[0] + 14.0, size_pos[1]], 16);
        let _ = drain_ui(&mut f_hov);
        let _ = send_pen(&mut f_hov, PenPhase::Hover, pen_pos, 20);
        let hov_msgs = drain_ui(&mut f_hov);
        let cancels: Vec<_> = hov_msgs.iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, palm, .. } => Some((*id, *palm)),
            _ => None,
        }).collect();
        assert_eq!(cancels.len(), 1, "hover entry cancels only in-zone adjustment");
        assert_eq!(cancels[0].1, PalmTouch::ROLLBACK);
        let _ = send_touch(&mut f_hov, 2, PointerPhase::Move, [size_pos[0] + 24.0, size_pos[1]], 25);
        assert!(drain_ui(&mut f_hov).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, .. })), "outside adjustment survives hover entry");

        let mut f_mid = make_fixture(Vec::new(), false);
        let _ = send_touch(&mut f_mid, 1, PointerPhase::Down, size_pos, 10);
        let _ = send_touch(&mut f_mid, 1, PointerPhase::Move, [size_pos[0] + 16.0, size_pos[1]], 12);
        let _ = send_touch(&mut f_mid, 2, PointerPhase::Down, strength_pos, 14);
        let _ = send_touch(&mut f_mid, 2, PointerPhase::Move, [strength_pos[0] + 16.0, strength_pos[1]], 16);
        let init_msgs = drain_ui(&mut f_mid);
        let size_id = init_msgs.iter().find_map(|m| match m {
            ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, position_logical, .. } if *position_logical == size_pos => Some(*id),
            _ => None,
        }).expect("size touch id");
        let strength_id = init_msgs.iter().find_map(|m| match m {
            ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, position_logical, .. } if *position_logical == strength_pos => Some(*id),
            _ => None,
        }).expect("strength touch id");
        assert!(send_pen(&mut f_mid, PenPhase::Down, pen_pos, 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(drain_ui(&mut f_mid).is_empty(), "both moved outside adjustments survive pen landing");

        f_mid.router.cancel_palm_touches(&[(size_id, ctk::PenTouchAction::Cancel)], 1.0, InputTimestamp::same(30 * ms), &mut |_| {});
        let mid_msgs = drain_ui(&mut f_mid);
        assert_eq!(mid_msgs.len(), 1, "mid-line rollback emits one Cancel");
        assert!(matches!(mid_msgs[0], ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, palm, .. } if id == size_id && palm == PalmTouch::ROLLBACK));

        let _ = send_touch(&mut f_mid, 1, PointerPhase::Move, [size_pos[0] + 32.0, size_pos[1]], 35);
        let _ = send_touch(&mut f_mid, 1, PointerPhase::Up, [size_pos[0] + 32.0, size_pos[1]], 40);
        assert!(drain_ui(&mut f_mid).is_empty(), "late tails of rolled-back Size press stay suppressed");

        let _ = send_touch(&mut f_mid, 2, PointerPhase::Move, [strength_pos[0] + 32.0, strength_pos[1]], 45);
        let _ = send_touch(&mut f_mid, 2, PointerPhase::Up, [strength_pos[0] + 32.0, strength_pos[1]], 50);
        let s_msgs = drain_ui(&mut f_mid);
        assert!(s_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, source: PointerSource::Touch { id }, .. } if *id == strength_id)));
        assert!(s_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up, source: PointerSource::Touch { id }, .. } if *id == strength_id)));

        let more_id = SurfaceId::popover(50);
        let more_other_id = SurfaceId::popover(51);
        let make_more_fixture = |surfaces: Vec<SurfaceEntry>, ignore_fingers: bool, pen_seen: bool| {
            let mut f = RouterFixture::new();
            f.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([1440, 900]),
                scale: 1.0,
                configured: true,
                ..ShellLayout::default()
            }, 1, |_| {});
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let rail = b.push(Rect::new(20.0, 200.0, 60.0, 200.0), true, None);
            let slider = b.push(Rect::new(820.0, 560.0, 140.0, 60.0), true, None);
            let button = b.push(Rect::new(820.0, 500.0, 140.0, 40.0), true, None);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == rail || r.id == slider { r.live_adjustment = true; }
                if r.id == slider || r.id == button { r.surface = Some(more_id); }
            }
            regions = regions.with_surfaces(Arc::from(surfaces.clone()), 8.0);
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 1,
                    regions: Arc::new(regions),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(surfaces.iter().map(|e| e.id).collect());
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: ignore_fingers },
                pen_seen,
            });
            f
        };
        let more_entry = SurfaceEntry::new(more_id, SurfacePreset::POPUP_MODAL.allow_pen_with_adjustment());
        let slider_pt = [908.0, 596.0];
        let btn_pt = [890.0, 520.0];
        let rail_pt = [50.0, 300.0];
        let paper_pt = [1088.0, 596.0];

        for (move_first, pen_lifts_first) in [(false, true), (false, false), (true, true)] {
            let mut fm = make_more_fixture(vec![more_entry], false, true);
            let _ = send_touch(&mut fm, 1, PointerPhase::Down, slider_pt, 10);
            if move_first { let _ = send_touch(&mut fm, 1, PointerPhase::Move, [slider_pt[0] + 12.0, slider_pt[1]], 15); }
            let _ = drain_ui(&mut fm);
            let acts = send_pen(&mut fm, PenPhase::Down, paper_pt, 220);
            assert!(acts.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })),
                "move_first={move_first} plf={pen_lifts_first}: opted-in More with held adjustment lets pen paint");
            assert!(!has_dismiss(&drain_ui(&mut fm)), "More stays open on pen Down");
            let _ = send_touch(&mut fm, 1, PointerPhase::Move, [slider_pt[0] + 24.0, slider_pt[1]], 240);
            if pen_lifts_first {
                let _ = send_pen(&mut fm, PenPhase::Up, paper_pt, 260);
                let _ = send_touch(&mut fm, 1, PointerPhase::Up, [slider_pt[0] + 24.0, slider_pt[1]], 280);
            } else {
                let _ = send_touch(&mut fm, 1, PointerPhase::Up, [slider_pt[0] + 24.0, slider_pt[1]], 260);
                let _ = send_pen(&mut fm, PenPhase::Up, paper_pt, 280);
            }
            assert!(!has_dismiss(&drain_ui(&mut fm)), "More stays open through both lifts");
        }

        let mut f_stale = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_stale, 1, PointerPhase::Down, slider_pt, 10);
        let _ = drain_ui(&mut f_stale);
        let new_entry = SurfaceEntry::new(more_other_id, SurfacePreset::POPUP_MODAL.allow_pen_with_adjustment());
        let mut regions2 = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build();
        regions2 = regions2.with_surfaces(Arc::from([new_entry]), 8.0);
        let _ = f_stale.shared.ui.install_presented(SampledPresentation {
            snapshot: PresentedHitSnapshot { scene_seq: 2, regions: Arc::new(regions2), geometry_generation: 2, ..PresentedHitSnapshot::default() },
            direct_scroll_targets: Vec::new(),
        });
        f_stale.shared.ui.set_live_surfaces(vec![new_entry.id]);
        assert!(send_pen(&mut f_stale, PenPhase::Down, paper_pt, 30).is_empty(), "stale generation must still block pen");

        let install_surfaces = |f: &mut RouterFixture, surfaces: Vec<SurfaceEntry>, seq: u64| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let rail = b.push(Rect::new(20.0, 200.0, 60.0, 200.0), true, None);
            let slider = b.push(Rect::new(820.0, 560.0, 140.0, 60.0), true, None);
            let button = b.push(Rect::new(820.0, 500.0, 140.0, 40.0), true, None);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == rail || r.id == slider { r.live_adjustment = true; }
                if r.id == slider || r.id == button { r.surface = Some(more_id); }
            }
            regions = regions.with_surfaces(Arc::from(surfaces.clone()), 8.0);
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot { scene_seq: seq, regions: Arc::new(regions), geometry_generation: seq, ..PresentedHitSnapshot::default() },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(surfaces.iter().map(|e| e.id).collect());
        };

        let mut f_unrel = make_more_fixture(Vec::new(), false, true);
        let _ = send_touch(&mut f_unrel, 1, PointerPhase::Down, rail_pt, 10);
        let unrel_down = drain_ui(&mut f_unrel);
        assert!(unrel_down.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
            "unrelated rail touch must actually capture before More is published");
        assert!(f_unrel.router.has_adjustment_capture(None, false, None));
        install_surfaces(&mut f_unrel, vec![more_entry], 2);
        assert!(send_pen(&mut f_unrel, PenPhase::Down, paper_pt, 30).is_empty(), "unrelated rail capture must not bypass More");
        assert!(send_pen(&mut f_unrel, PenPhase::Up, paper_pt, 40).is_empty());
        assert!(has_dismiss(&drain_ui(&mut f_unrel)), "unrelated rail capture dismisses More on pen release");

        let mut f_btn = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_btn, 1, PointerPhase::Down, btn_pt, 10);
        let btn_down = drain_ui(&mut f_btn);
        assert!(btn_down.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
            "button in More must actually capture");
        assert!(send_pen(&mut f_btn, PenPhase::Down, paper_pt, 30).is_empty(), "non-adjustment button in More must still block pen");

        let menu_entry = SurfaceEntry::new(SurfaceId::menu(99), SurfacePreset::POPUP_MENU);
        let mut f_menu = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_menu, 1, PointerPhase::Down, slider_pt, 10);
        let menu_slider_down = drain_ui(&mut f_menu);
        assert!(menu_slider_down.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
            "More slider must actually capture before menu opens above it");
        assert!(f_menu.router.has_adjustment_capture(None, false, None));
        install_surfaces(&mut f_menu, vec![more_entry, menu_entry], 2);
        assert!(send_pen(&mut f_menu, PenPhase::Down, paper_pt, 30).is_empty(), "menu above More must still block pen");
        assert!(send_pen(&mut f_menu, PenPhase::Up, paper_pt, 40).is_empty());
        assert!(has_dismiss(&drain_ui(&mut f_menu)), "menu above More dismisses on pen release");

        let mut f_ign = make_more_fixture(vec![more_entry], true, false);
        let _ = send_touch(&mut f_ign, 1, PointerPhase::Down, slider_pt, 10);
        let _ = drain_ui(&mut f_ign);
        assert!(send_pen(&mut f_ign, PenPhase::Down, paper_pt, 30).is_empty(), "Ignore Fingers must still block pen even before pen_seen");

        let mut f_palm = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_palm, 1, PointerPhase::Down, slider_pt, 10);
        let _ = drain_ui(&mut f_palm);
        assert!(send_pen(&mut f_palm, PenPhase::Down, [slider_pt[0] - 80.0, slider_pt[1] - 40.0], 30).is_empty(),
            "held adjustment inside arriving pen palm zone must still block pen and cancel palm");

        let mut f_mouse = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_mouse, 1, PointerPhase::Down, slider_pt, 10);
        let _ = drain_ui(&mut f_mouse);
        let _ = f_mouse.send(RouterInput::PointerMove { buttons: None, position_logical: paper_pt, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(25 * ms) });
        let m_acts = f_mouse.send(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None, time: InputTimestamp::same(30 * ms) });
        assert!(!m_acts.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })), "mouse must stay blocked even while finger holds adjustment in More");
        assert!(has_dismiss(&drain_ui(&mut f_mouse)), "mouse outside More dismisses More");

        let mut f_drained = make_more_fixture(vec![more_entry], false, true);
        let _ = send_touch(&mut f_drained, 1, PointerPhase::Down, slider_pt, 10);
        let _ = send_touch(&mut f_drained, 2, PointerPhase::Down, slider_pt, 15);
        let drained_msgs = drain_ui(&mut f_drained);
        let b_id = drained_msgs.iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, .. } => Some(*id),
            _ => None,
        }).nth(1).expect("second touch id");
        f_drained.shared.ui.set_drained_touches(vec![b_id]);
        let _ = send_touch(&mut f_drained, 1, PointerPhase::Up, slider_pt, 20);
        let _ = drain_ui(&mut f_drained);
        assert!(send_pen(&mut f_drained, PenPhase::Down, paper_pt, 30).is_empty(),
            "drained duplicate press must not bypass More after first finger lifts");
        assert!(send_pen(&mut f_drained, PenPhase::Up, paper_pt, 40).is_empty());
        assert!(has_dismiss(&drain_ui(&mut f_drained)), "More dismissed when only drained press remains");
    }

    #[test]
    fn pen_and_finger_pair_on_separate_adjustments_with_palm_and_dismissal_policy() {
        use crate::state::{PresentedPalm, SampledPresentation, SurfaceSize};
        use ctk_scene::{HitRegionBuilder, SurfaceEntry, SurfaceId, SurfacePreset};
        let popup_id = SurfaceId::popover(81);
        let block_id = SurfaceId::popover(82);
        let make_fixture = |surfaces: Vec<SurfaceEntry>, ignore_fingers: bool, with_allow_finger: bool| {
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let size_adj = b.push(Rect::new(20.0, 40.0, 120.0, 60.0), true, None);
            let strength_adj = b.push(Rect::new(20.0, 120.0, 120.0, 60.0), true, None);
            let pen_adj = b.push(Rect::new(400.0, 260.0, 120.0, 60.0), true, None);
            let in_zone_a = b.push(Rect::new(500.0, 310.0, 120.0, 60.0), true, None);
            let in_zone_b = b.push(Rect::new(500.0, 380.0, 120.0, 60.0), true, None);
            let _unmarked = b.push(Rect::new(20.0, 200.0, 120.0, 60.0), true, None);
            let exclusive_rail = b.push(Rect::new(20.0, 280.0, 120.0, 60.0), true, None);
            b.set_exclusive_touch(exclusive_rail);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if [size_adj, strength_adj, pen_adj, in_zone_a, in_zone_b, exclusive_rail].contains(&r.id) {
                    r.live_adjustment = true;
                }
                if with_allow_finger && (r.id == size_adj || r.id == strength_adj) {
                    r.allow_finger = true;
                }
            }
            let mut f = RouterFixture::new();
            f.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([800, 600]),
                scale: 1.0,
                configured: true,
                ..ShellLayout::default()
            }, 1, |_| {});
            let live: Vec<SurfaceId> = surfaces.iter().map(|s| s.id).collect();
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 1,
                    regions: Arc::new(regions.with_surfaces(Arc::from(surfaces), 8.0)),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(live);
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: ignore_fingers },
                pen_seen: true,
            });
            f
        };
        let ms = 1_000_000u64;
        let send_pen_id = |f: &mut RouterFixture, tool_id: u64, phase: PenPhase, pos: [f32; 2], t_ms: u64| {
            let sample = Sample {
                position: pos, pressure: 0.5, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0,
                time_ns: t_ms * ms, phase, estimate: None,
            };
            let norm = f.normalizers.entry(tool_id).or_default();
            let batch = test_batch_with(norm, tool_id, content_input::PressButton::Primary, BatchKind::Real, &[sample]);
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let send_touch = |f: &mut RouterFixture, slot: i32, phase: PointerPhase, pos: [f32; 2], t_ms: u64| {
            f.send(RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
            })
        };
        let drain_ui = |f: &mut RouterFixture| -> Vec<ShellUiMsg> {
            let msgs: Vec<_> = f.ui_rx.try_iter().collect();
            for m in &msgs {
                if let ShellUiMsg::Pointer { presentation: Some(p), .. } = m {
                    f.shared.ui.unpin_scene(p.scene_seq, 1);
                }
            }
            msgs
        };
        let has_dismiss = |msgs: &[ShellUiMsg]| msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. }));

        let size_pos = [60.0, 70.0];
        let strength_pos = [60.0, 150.0];
        let pen_adj_pos = [460.0, 290.0];
        let in_zone_a_pos = [540.0, 340.0];
        let in_zone_b_pos = [540.0, 410.0];
        let unmarked_pos = [60.0, 230.0];
        let exclusive_pos = [60.0, 310.0];

        {
            let mut f = make_fixture(vec![SurfaceEntry::new(popup_id, SurfacePreset::POPUP_PREVIEW)], false, false);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 10).is_empty());
            let p_msgs = drain_ui(&mut f);
            assert!(p_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, .. } if *palm == PalmTouch::NONE)));
            assert!(send_touch(&mut f, 1, PointerPhase::Down, strength_pos, 20).is_empty());
            let t_msgs = drain_ui(&mut f);
            assert!(t_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { .. }, palm, .. } if *palm == PalmTouch::PAIRED_CONTROL)));
            assert!(f.router.second_tap.interface_press.is_some(), "paired control touch arms second_tap normally");
            assert!(send_touch(&mut f, 2, PointerPhase::Down, in_zone_a_pos, 25).is_empty());
            assert!(drain_ui(&mut f).is_empty(), "in-zone touch still suppressed while pen holds adjustment");
            assert!(f.shared.ui.input_pins.lock().unwrap().is_empty());
            for (slot, pos) in [(3, unmarked_pos), (4, exclusive_pos)] {
                assert!(send_touch(&mut f, slot, PointerPhase::Down, pos, 30 + slot as u64).is_empty());
                assert!(drain_ui(&mut f).is_empty(), "slot {slot} must not pair with pen on adjustment");
                assert!(f.shared.ui.input_pins.lock().unwrap().is_empty());
                let _ = send_touch(&mut f, slot, PointerPhase::Up, pos, 35 + slot as u64);
            }
            let _ = send_pen_id(&mut f, 7, PenPhase::Up, pen_adj_pos, 50);
            let _ = send_touch(&mut f, 1, PointerPhase::Up, strength_pos, 55);
            assert!(!has_dismiss(&drain_ui(&mut f)), "paired pen-first controls preserve non-blocking popup");
        }

        for move_first in [false, true] {
            let mut f = make_fixture(vec![SurfaceEntry::new(popup_id, SurfacePreset::POPUP_PREVIEW)], false, false);
            assert!(send_touch(&mut f, 1, PointerPhase::Down, size_pos, 10).is_empty());
            if move_first {
                assert!(send_touch(&mut f, 1, PointerPhase::Move, [size_pos[0] + 18.0, size_pos[1]], 15).is_empty());
            }
            let _ = drain_ui(&mut f);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
            let msgs = drain_ui(&mut f);
            assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })), "move_first={move_first}: outside adjustment touch spared by pen on adjustment");
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, popup_state, .. } if *palm == PalmTouch::PAIRED_CONTROL && popup_state.closed_down().is_empty() && popup_state.candidates().is_empty())));
            assert!(!has_dismiss(&msgs), "move_first={move_first}: surviving pair skips popup dismissal");
            let _ = send_touch(&mut f, 1, PointerPhase::Move, [size_pos[0] + 30.0, size_pos[1]], 30);
            assert!(drain_ui(&mut f).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, source: PointerSource::Touch { .. }, .. })));
            let _ = send_pen_id(&mut f, 7, PenPhase::Up, pen_adj_pos, 40);
            let _ = send_touch(&mut f, 1, PointerPhase::Up, [size_pos[0] + 30.0, size_pos[1]], 45);
            assert!(!has_dismiss(&drain_ui(&mut f)), "move_first={move_first}: lifts preserve non-blocking popup");
        }

        {
            let mut f = make_fixture(vec![SurfaceEntry::new(popup_id, SurfacePreset::POPUP_PREVIEW)], false, false);
            assert!(send_touch(&mut f, 1, PointerPhase::Down, [in_zone_a_pos[0] - 20.0, in_zone_a_pos[1]], 10).is_empty());
            assert!(send_touch(&mut f, 1, PointerPhase::Move, in_zone_a_pos, 15).is_empty());
            let _ = drain_ui(&mut f);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
            let msgs = drain_ui(&mut f);
            let cancels: Vec<_> = msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, palm, .. } if *palm == PalmTouch::ROLLBACK)).collect();
            assert_eq!(cancels.len(), 1, "in-zone moved finger rolls back");
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, .. } if *palm == PalmTouch::NONE)));
            let _ = send_pen_id(&mut f, 7, PenPhase::Up, pen_adj_pos, 30);
            assert!(has_dismiss(&drain_ui(&mut f)), "in-zone touch alone does not suppress normal popup dismissal");
            assert!(send_touch(&mut f, 1, PointerPhase::Up, in_zone_a_pos, 35).is_empty());
            assert!(drain_ui(&mut f).is_empty(), "late lift of rolled-back in-zone touch stays suppressed");
        }

        {
            let mut f = make_fixture(Vec::new(), false, false);
            let _ = send_touch(&mut f, 1, PointerPhase::Down, [in_zone_a_pos[0] - 18.0, in_zone_a_pos[1]], 10);
            let _ = send_touch(&mut f, 1, PointerPhase::Move, in_zone_a_pos, 12);
            let _ = send_touch(&mut f, 2, PointerPhase::Down, [in_zone_b_pos[0] - 18.0, in_zone_b_pos[1]], 14);
            let _ = send_touch(&mut f, 2, PointerPhase::Move, in_zone_b_pos, 16);
            let _ = drain_ui(&mut f);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
            let msgs = drain_ui(&mut f);
            let rollbacks = msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, palm, .. } if *palm == PalmTouch::ROLLBACK)).count();
            assert_eq!(rollbacks, 2, "both moved in-zone fingers roll back");
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, .. } if *palm == PalmTouch::NONE)));
        }

        {
            let mut f = make_fixture(Vec::new(), false, false);
            let _ = send_touch(&mut f, 1, PointerPhase::Down, [in_zone_a_pos[0] - 18.0, in_zone_a_pos[1]], 10);
            let _ = send_touch(&mut f, 1, PointerPhase::Move, in_zone_a_pos, 12);
            let _ = send_touch(&mut f, 2, PointerPhase::Down, size_pos, 14);
            let _ = send_touch(&mut f, 3, PointerPhase::Down, unmarked_pos, 16);
            let init = drain_ui(&mut f);
            let id_in = init.iter().find_map(|m| match m { ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, position_logical, .. } if position_logical[0] > 400.0 => Some(*id), _ => None }).unwrap();
            let id_out = init.iter().find_map(|m| match m { ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, position_logical, .. } if *position_logical == size_pos => Some(*id), _ => None }).unwrap();
            let id_un = init.iter().find_map(|m| match m { ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Touch { id }, position_logical, .. } if *position_logical == unmarked_pos => Some(*id), _ => None }).unwrap();
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
            let msgs = drain_ui(&mut f);
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, palm, .. } if *id == id_in && *palm == PalmTouch::ROLLBACK)));
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, palm, .. } if *id == id_un && *palm == PalmTouch::NONE)));
            assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, source: PointerSource::Touch { id }, .. } if *id == id_out)));
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, .. } if *palm == PalmTouch::PAIRED_CONTROL)));
            let _ = send_touch(&mut f, 2, PointerPhase::Move, [size_pos[0] + 24.0, size_pos[1]], 30);
            assert!(drain_ui(&mut f).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, source: PointerSource::Touch { id }, .. } if *id == id_out)));
        }

        for pen_first in [true, false] {
            let mut f = make_fixture(Vec::new(), true, true);
            if pen_first {
                assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 10).is_empty());
                let _ = drain_ui(&mut f);
                assert!(send_touch(&mut f, 1, PointerPhase::Down, size_pos, 20).is_empty());
                assert!(drain_ui(&mut f).is_empty(), "allow_finger cannot spare an ignored pair (pen first)");
            } else {
                assert!(send_touch(&mut f, 1, PointerPhase::Down, size_pos, 10).is_empty());
                let _ = drain_ui(&mut f);
                assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
                let msgs = drain_ui(&mut f);
                assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })), "ignored controls cancel touch on pen Down");
                assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { tool_id: 7 }, palm, .. } if *palm == PalmTouch::NONE)));
            }
        }

        {
            let mut f = make_fixture(Vec::new(), false, false);
            assert!(send_touch(&mut f, 1, PointerPhase::Down, size_pos, 10).is_empty());
            let _ = drain_ui(&mut f);
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let s_id = b.push(Rect::new(20.0, 40.0, 120.0, 60.0), true, None);
            let p_id = b.push(Rect::new(400.0, 260.0, 120.0, 60.0), true, None);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) { if r.id == s_id || r.id == p_id { r.live_adjustment = true; } }
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 2,
                    regions: Arc::new(regions.with_surfaces(Arc::from([SurfaceEntry::new(block_id, SurfacePreset::POPUP_MODAL)]), 8.0)),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_live_surfaces(vec![block_id]);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 20).is_empty());
            let msgs = drain_ui(&mut f);
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })), "blocking popup suppresses pairing");
            assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, source: PointerSource::Pen { .. }, .. })));
        }

        {
            let mut f = make_fixture(Vec::new(), false, false);
            assert!(send_pen_id(&mut f, 7, PenPhase::Down, pen_adj_pos, 10).is_empty());
            assert!(send_pen_id(&mut f, 8, PenPhase::Down, unmarked_pos, 15).is_empty());
            let _ = drain_ui(&mut f);
            assert!(send_touch(&mut f, 1, PointerPhase::Down, strength_pos, 20).is_empty());
            assert!(drain_ui(&mut f).is_empty(), "unrelated live pen on unmarked UI blocks pairing");
            assert!(f.shared.ui.input_pins.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn adjustment_bounds_preserve_router_winners_for_menu_hole_and_covered_slider_and_track_motion_without_rebuild() {
        let ms = 1_000_000u64;
        let t = |n: u64| InputTimestamp::same(n * ms);

        let mut f = RouterFixture::new();
        f.router.store_layout(ShellLayout {
            geometry_epoch: 1,
            size: crate::state::SurfaceSize::Logical([600, 600]),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        }, 0, |_| {});
        f.shared.ui.set_palm(crate::state::PresentedPalm {
            policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: true },
            pen_seen: true,
        });

        let mut hb = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let hole_slider = hb.push(Rect::new(20.0, 20.0, 80.0, 80.0), true, None);
        hb.set_mask(hole_slider, ctk_scene::HitMask::OutsideCircle { center: [40.0, 40.0], radius: 20.0 });
        hb.set_allow_finger(hole_slider, true);
        let covered_slider = hb.push(Rect::new(200.0, 20.0, 80.0, 80.0), true, None);
        hb.set_allow_finger(covered_slider, true);
        hb.push(Rect::new(200.0, 20.0, 80.0, 80.0), true, None);
        let menu_slider = hb.push(Rect::new(360.0, 20.0, 80.0, 80.0), true, None);
        hb.set_allow_finger(menu_slider, true);
        let mut regions = hb.build();
        for idx in [0usize, 1, 3] {
            Arc::make_mut(&mut regions.0)[idx].live_adjustment = true;
        }
        f.shared.ui.publish_presented_hits(1, regions.clone());
        let snap = f.shared.ui.presented_hits();
        assert_eq!(snap.regions.live_adjustment_bounds(ctk_scene::Size::new(600.0, 600.0), &[], &[]).len(), 3);

        let send_pinned = |fix: &mut RouterFixture, input: RouterInput, pin: &Arc<crate::state::PresentedHitSnapshot>| {
            let mut out = Vec::new();
            fix.router.handle_pinned(input, Some(pin), |a| out.push(a));
            out
        };

        for slot in [101i32, 202] {
            let base = slot as u64;
            let acts = send_pinned(&mut f, RouterInput::touch_frame(1.0, vec![
                TouchInput { slot, phase: PointerPhase::Down, position_logical: Some([60.0, 60.0]), press_grant: None, time: t(10 + base) },
                TouchInput { slot, phase: PointerPhase::Up, position_logical: Some([60.0, 60.0]), press_grant: None, time: t(11 + base) },
            ]).unwrap(), &snap);
            assert!(acts.iter().any(|a| matches!(a, RouterAction::ContentTouch(_))), "slot {slot}: hole must reach content");
            assert!(f.ui_rx.try_iter().next().is_none(), "slot {slot}: hole must not deliver UI touch");

            let _ = send_pinned(&mut f, RouterInput::touch_frame(1.0, vec![
                TouchInput { slot: slot + 1, phase: PointerPhase::Down, position_logical: Some([240.0, 60.0]), press_grant: None, time: t(20 + base) },
                TouchInput { slot: slot + 1, phase: PointerPhase::Up, position_logical: Some([240.0, 60.0]), press_grant: None, time: t(21 + base) },
            ]).unwrap(), &snap);
            assert!(f.ui_rx.try_iter().next().is_none(), "slot {slot}: unmarked cover over slider must suppress finger");
        }

        f.shared.ui.set_palm(crate::state::PresentedPalm::default());
        let mut menu_regions = regions.with_surfaces(Arc::from([test_menu_surface(1, None)]), 8.0);
        menu_regions.4 = Some(ctk_scene::PresentedMenu {
            generation: 1,
            panes: Arc::from([ctk_scene::PresentedMenuPane {
                id: 1,
                rows_id: 1,
                outline: ctk_scene::PopupOutline {
                    rect: Rect::new(360.0, 20.0, 80.0, 80.0),
                    radius: 0.0,
                    shape: ctk_scene::ShapeKind::Squircle,
                    pointer: None,
                },
                rows: Arc::from([(0usize, Rect::new(360.0, 20.0, 80.0, 80.0))]),
            }]),
        });
        f.shared.ui.publish_presented_hits(2, menu_regions);
        let menu_snap = f.shared.ui.presented_hits();
        for slot in [105i32, 206] {
            let base = slot as u64;
            let _ = send_pinned(&mut f, RouterInput::touch_frame(1.0, vec![
                TouchInput { slot, phase: PointerPhase::Down, position_logical: Some([400.0, 60.0]), press_grant: None, time: t(30 + base) },
                TouchInput { slot, phase: PointerPhase::Up, position_logical: Some([400.0, 60.0]), press_grant: None, time: t(31 + base) },
            ]).unwrap(), &menu_snap);
            let msgs: Vec<_> = f.ui_rx.try_iter().collect();
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::MenuGesture { .. } | ShellUiMsg::MenuPointerClick { .. })), "slot {slot}: overlapped menu must win");
            assert!(!msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { .. })), "slot {slot}: overlapped menu must not leak Pointer to slider");
        }

        for with_pen in [false, true] {
            let mut m = RouterFixture::new();
            m.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: crate::state::SurfaceSize::Logical([600, 600]),
                scale: 1.0,
                configured: true,
                ..ShellLayout::default()
            }, 0, |_| {});
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(600.0, 600.0), 1.0);
            let tx = scene.transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            let mut slider_hb = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            slider_hb.push(Rect::new(20.0, 40.0, 40.0, 120.0), true, None);
            let mut slider_regions = slider_hb.build().with_transform_bands(vec![(
                ctk_scene::TransformClipBand { start: 0, end: 1, transform: tx, clip: None, scale: [1.0, 1.0], point_only: false },
                [0.0, 0.0],
            )]);
            Arc::make_mut(&mut slider_regions.0)[0].live_adjustment = true;
            scene.hit_regions = slider_regions;
            let frame = crate::state::Frame {
                content_gesture: None,
                editor_edge_back: None,
                platform: Arc::default(),
                scene_seq: 1,
                configure_generation: 1,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                scene,
                direct_scroll_targets: Vec::new(),
                chrome_backdrop: None,
            };

            let scrolls = ctk_scene::ScrollTree::new();
            let mut transforms = frame.scene.transforms.clone();
            let sample_a = m.shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
            assert!(m.shared.ui.install_presented(sample_a));
            let snap_a = m.shared.ui.presented_hits();
            assert_eq!(snap_a.regions.live_adjustment_bounds(ctk_scene::Size::new(600.0, 600.0), &snap_a.scroll_hits, &snap_a.transform_offsets), vec![Rect::new(20.0, 40.0, 40.0, 120.0)]);

            if with_pen {
                let (pen_ok, _) = m.pen(50, PenPhase::Down, [450.0, 300.0], 10 * ms);
                assert!(pen_ok);
            }
            let _ = send_pinned(&mut m, RouterInput::touch_frame(1.0, vec![
                TouchInput { slot: 7, phase: PointerPhase::Down, position_logical: Some([40.0, 100.0]), press_grant: None, time: t(15) },
            ]).unwrap(), &snap_a);
            let down_msgs: Vec<_> = m.ui_rx.try_iter().collect();
            assert_eq!(down_msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })).count(), 1);

            let late_a = m.shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
            transforms.set_translation(tx, [100.0, 30.0]);
            let prev = m.shared.ui.presented_hits.load();
            let sample_b = m.shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, Some(&prev)).unwrap();
            assert_eq!(sample_b.snapshot.scene_seq, 1);
            assert!(m.shared.ui.install_presented(sample_b));
            assert!(!m.shared.ui.install_presented(late_a));

            let snap_b = m.shared.ui.presented_hits();
            assert_eq!(snap_b.scene_seq, 1);
            assert_eq!(snap_b.regions.live_adjustment_bounds(ctk_scene::Size::new(600.0, 600.0), &snap_b.scroll_hits, &snap_b.transform_offsets), vec![Rect::new(120.0, 70.0, 40.0, 120.0)]);

            let move_acts = m.send(RouterInput::touch_frame(1.0, vec![
                TouchInput { slot: 7, phase: PointerPhase::Move, position_logical: Some([40.0, 120.0]), press_grant: None, time: t(25) },
            ]).unwrap());
            assert!(move_acts.is_empty(), "held Size must not retarget to content when moved without rebuild");
            let move_msgs: Vec<_> = m.ui_rx.try_iter().collect();
            assert_eq!(move_msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, .. })).count(), 1);
            assert!(!move_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel | PointerPhase::Up, .. })));

            let removed = crate::state::Frame {
                content_gesture: None,
                editor_edge_back: None,
                platform: Arc::default(),
                scene_seq: 2,
                configure_generation: 1,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                scene: ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(600.0, 600.0), 1.0),
                direct_scroll_targets: Vec::new(),
                chrome_backdrop: None,
            };
            m.shared.ui.present_frame(&removed);
            let snap_empty = m.shared.ui.presented_hits();
            assert!(snap_empty.regions.live_adjustment_bounds(ctk_scene::Size::new(600.0, 600.0), &snap_empty.scroll_hits, &snap_empty.transform_offsets).is_empty());

            let up_acts = m.send(RouterInput::touch_frame(1.0, vec![
                TouchInput { slot: 7, phase: PointerPhase::Up, position_logical: Some([40.0, 120.0]), press_grant: None, time: t(35) },
            ]).unwrap());
            assert!(up_acts.is_empty());
            let end_count = m.ui_rx.try_iter().filter(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Up | PointerPhase::Cancel, .. })).count();
            assert_eq!(end_count, 1, "with_pen={with_pen}: must deliver at most one ordinary end");
            if with_pen {
                let (pen_move, _) = m.pen(50, PenPhase::Move, [460.0, 310.0], 40 * ms);
                assert!(pen_move);
                let _ = m.pen(50, PenPhase::Up, [460.0, 310.0], 45 * ms);
            }
        }
    }

    #[test]
    fn auto_hand_survives_unclear_pen_move_for_new_and_moving_adjustments() {
        use crate::state::{PresentedHitSnapshot, PresentedPalm, SampledPresentation, ShellLayout, SurfaceSize};

        let make_fixture = || {
            let mut f = RouterFixture::new();
            f.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([1400, 820]),
                scale: 1.0,
                configured: true,
                ..ShellLayout::default()
            }, 1, |_| {});
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let left_rail = b.push(Rect::new(10.0, 440.0, 50.0, 120.0), true, None);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == left_rail { r.live_adjustment = true; }
            }
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 1,
                    regions: Arc::new(regions),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            f
        };
        let ms = 1_000_000u64;
        let send_pen = |f: &mut RouterFixture, tool: content_input::ToolKind, phase: PenPhase, pos: [f32; 2], tilt: [f32; 2], t_ms: u64| {
            let device = Arc::new(InputDevice::pen(7, Default::default(), Default::default(), 1));
            let meta = BatchMeta::new(device, 7, tool, content_input::SampleFlags::NONE, t_ms * ms);
            let sample = Sample {
                position: pos,
                pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 },
                tilt,
                twist: 0.0,
                distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
                time_ns: t_ms * ms,
                phase,
                estimate: None,
            };
            let batch = f.normalizers.entry(7).or_default().normalize_real(meta, &[sample]).pop().expect("batch");
            f.send(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None }))
        };
        let send_touch = |f: &mut RouterFixture, slot: i32, phase: PointerPhase, pos: [f32; 2], t_ms: u64| {
            f.send(RouterInput::Touch {
                scale: 1.0,
                contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t_ms * ms) }],
            })
        };
        let drain_ui = |f: &mut RouterFixture| -> Vec<ShellUiMsg> {
            let msgs: Vec<_> = f.ui_rx.try_iter().collect();
            for m in &msgs {
                if let ShellUiMsg::Pointer { presentation: Some(p), .. } = m {
                    f.shared.ui.unpin_scene(p.scene_seq, 1);
                }
            }
            msgs
        };

        let pen_down = [183.0, 354.0];
        let pen_move = [183.0, 354.0];
        let rail = [33.0, 504.0];

        for tool in [content_input::ToolKind::Pen, content_input::ToolKind::Eraser] {
            let mut f = make_fixture();
            assert!(send_pen(&mut f, tool, PenPhase::Down, pen_down, [0.35, 0.40], 10).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            assert!(send_pen(&mut f, tool, PenPhase::Move, pen_move, [0.10, 0.40], 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            let _ = send_touch(&mut f, 1, PointerPhase::Down, rail, 30);
            let msgs = drain_ui(&mut f);
            assert!(msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, palm, .. } if *palm == PalmTouch::WAIT_FOR_SLOP)),
                "{tool:?}: unclear Move must keep Right hand and admit left rail (count={})", msgs.len());

            let mut moving = make_fixture();
            let _ = send_touch(&mut moving, 1, PointerPhase::Down, rail, 5);
            let _ = send_touch(&mut moving, 1, PointerPhase::Move, [rail[0], rail[1] - 18.0], 10);
            let _ = drain_ui(&mut moving);
            assert!(send_pen(&mut moving, tool, PenPhase::Down, pen_down, [0.35, 0.40], 15).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            assert!(send_pen(&mut moving, tool, PenPhase::Move, pen_move, [0.10, 0.40], 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
            let _ = send_touch(&mut moving, 1, PointerPhase::Move, [rail[0], rail[1] - 32.0], 25);
            let moving_msgs = drain_ui(&mut moving);
            assert!(!moving_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Cancel, .. })));
            assert!(moving_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Move, .. })),
                "{tool:?}: already moving slider survives unclear Move (count={})", moving_msgs.len());
        }

        let mut tiltless = make_fixture();
        assert!(send_pen(&mut tiltless, content_input::ToolKind::Pen, PenPhase::Down, pen_down, [0.0, 0.0], 10).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        assert!(send_pen(&mut tiltless, content_input::ToolKind::Pen, PenPhase::Move, pen_move, [0.0, 0.0], 20).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let _ = send_touch(&mut tiltless, 1, PointerPhase::Down, rail, 30);
        assert!(drain_ui(&mut tiltless).is_empty(), "tiltless pen stays unknown and suppresses 225 deg rail");

        let make_scaled = |rail_rect: Rect| {
            let mut f = RouterFixture::new();
            f.router.store_layout(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([960, 600]),
                scale: 2.0,
                configured: true,
                ..ShellLayout::default()
            }, 1, |_| {});
            let mut b = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            let id = b.push(rail_rect, true, None);
            let mut regions = b.build();
            for r in Arc::make_mut(&mut regions.0) {
                if r.id == id { r.live_adjustment = true; }
            }
            let _ = f.shared.ui.install_presented(SampledPresentation {
                snapshot: PresentedHitSnapshot {
                    scene_seq: 1,
                    regions: Arc::new(regions),
                    geometry_generation: 1,
                    ..PresentedHitSnapshot::default()
                },
                direct_scroll_targets: Vec::new(),
            });
            f.shared.ui.set_palm(PresentedPalm {
                policy: PalmPolicy { drawing_hand: ctk::DrawingHand::Auto, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            f
        };
        let send_pen_s = |f: &mut RouterFixture, (dev, contact, tool): (u64, u64, content_input::ToolKind), samples: &[(PenPhase, [f32; 2], [f32; 2], u64)]| {
            let device = Arc::new(InputDevice::pen(dev, Default::default(), Default::default(), 1));
            let built: Vec<_> = samples.iter().map(|&(phase, pos, tilt, time_ns)| Sample {
                position: pos,
                pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 },
                tilt,
                twist: 0.0,
                distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 },
                time_ns,
                phase,
                estimate: None,
            }).collect();
            let meta = BatchMeta::new(device, contact, tool, content_input::SampleFlags::NONE, built.last().unwrap().time_ns);
            let batches = f.normalizers.entry(contact).or_default().normalize_real(meta, &built);
            let mut acts = Vec::new();
            for batch in batches {
                acts.extend(f.send(RouterInput::Contact(ContactInput { batch, scale: 2.0, modifiers: KeyModifiers::default(), press_grant: None })));
            }
            acts
        };
        let send_touch_s = |f: &mut RouterFixture, slot: i32, phase: PointerPhase, phys: [f32; 2], time_ns: u64| {
            f.send(RouterInput::Touch {
                scale: 2.0,
                contacts: vec![TouchInput { slot, phase, position_logical: Some([phys[0] * 0.5, phys[1] * 0.5]), press_grant: None, time: InputTimestamp::same(time_ns) }],
            })
        };

        let right_rail = Rect::new(912.0, 100.0, 48.0, 300.0);
        let left_rail_s = Rect::new(0.0, 100.0, 48.0, 300.0);
        let clear_r = [0.349_f32, 0.0];
        let clear_l = [-0.349_f32, 0.0];
        let unclear = [0.0_f32, 0.349];

        for (label, up_pt, finger_pt, batched) in [
            ("B6 single", [1800.0, 308.5], [1872.9, 344.8], false),
            ("B6 batched", [1800.0, 308.5], [1872.9, 344.8], true),
            ("B9 single", [1832.0, 296.5], [1872.9, 332.8], false),
        ] {
            for tool in [content_input::ToolKind::Pen, content_input::ToolKind::Eraser] {
                let mut f = make_scaled(right_rail);
                let id = (541, 1, tool);
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Down, [1872.0, 351.5], clear_r, 10 * ms)]);
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Move, up_pt, clear_r, 20 * ms)]);
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Up, up_pt, clear_r, 30 * ms)]);
                let _ = drain_ui(&mut f);
                if batched {
                    let _ = send_pen_s(&mut f, id, &[
                        (PenPhase::Hover, up_pt, unclear, 30 * ms),
                        (PenPhase::Hover, [up_pt[0] - 0.1, up_pt[1] + 0.1], unclear, 38 * ms),
                    ]);
                } else {
                    let _ = send_pen_s(&mut f, id, &[(PenPhase::Hover, up_pt, unclear, 30 * ms)]);
                    let _ = send_pen_s(&mut f, id, &[(PenPhase::Hover, [up_pt[0] - 0.1, up_pt[1] + 0.1], unclear, 38 * ms)]);
                }
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Hover, [up_pt[0] - 0.2, up_pt[1] + 0.2], unclear, 55 * ms)]);
                let _ = drain_ui(&mut f);
                let _ = send_touch_s(&mut f, 1, PointerPhase::Down, finger_pt, 80 * ms);
                let _ = send_touch_s(&mut f, 1, PointerPhase::Move, [finger_pt[0], finger_pt[1] + 31.0], 100 * ms);
                let _ = send_touch_s(&mut f, 1, PointerPhase::Up, [finger_pt[0], finger_pt[1] + 31.0], 120 * ms);
                let msgs = drain_ui(&mut f);
                assert!(msgs.is_empty(), "{label} {tool:?}: continuous hover must keep Right hand and suppress finger, got count={}", msgs.len());
                let _ = f.send(RouterInput::ContactLeave { contact: 1, time_ns: 200 * ms });
                let _ = drain_ui(&mut f);
                let _ = send_touch_s(&mut f, 2, PointerPhase::Down, finger_pt, 220 * ms);
                let after_exit = drain_ui(&mut f);
                assert!(after_exit.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                    "{label} {tool:?}: after Exit with no anchor, finger reaches rail again");
            }
        }

        let mut paper = make_scaled(right_rail);
        let pid = (541, 1, content_input::ToolKind::Pen);
        assert!(send_pen_s(&mut paper, pid, &[(PenPhase::Down, [1600.0, 308.5], clear_r, 10 * ms)]).iter().any(|a| matches!(a, RouterAction::ContentContact { .. })));
        let _ = send_pen_s(&mut paper, pid, &[(PenPhase::Up, [1800.0, 308.5], clear_r, 30 * ms)]);
        let _ = send_pen_s(&mut paper, pid, &[(PenPhase::Hover, [1800.0, 308.5], unclear, 30 * ms)]);
        let _ = drain_ui(&mut paper);
        let _ = send_touch_s(&mut paper, 1, PointerPhase::Down, [1872.9, 344.8], 80 * ms);
        assert!(drain_ui(&mut paper).is_empty(), "paper Up -> same-time unclear hover keeps Right hand");

        let mut mirrored = make_scaled(left_rail_s);
        let mid = (541, 1, content_input::ToolKind::Pen);
        let _ = send_pen_s(&mut mirrored, mid, &[(PenPhase::Down, [48.0, 351.5], clear_l, 10 * ms)]);
        let _ = send_pen_s(&mut mirrored, mid, &[(PenPhase::Up, [120.0, 308.5], clear_l, 30 * ms)]);
        let _ = send_pen_s(&mut mirrored, mid, &[(PenPhase::Hover, [120.0, 308.5], unclear, 30 * ms)]);
        let _ = drain_ui(&mut mirrored);
        let _ = send_touch_s(&mut mirrored, 1, PointerPhase::Down, [47.1, 344.8], 80 * ms);
        assert!(drain_ui(&mut mirrored).is_empty(), "mirrored Left hand survives same-time unclear hover");

        let mut rev = make_scaled(right_rail);
        let rid = (541, 1, content_input::ToolKind::Pen);
        let _ = send_pen_s(&mut rev, rid, &[(PenPhase::Down, [1872.0, 351.5], clear_r, 10 * ms)]);
        let _ = send_pen_s(&mut rev, rid, &[(PenPhase::Up, [1800.0, 308.5], clear_r, 30 * ms)]);
        let _ = send_pen_s(&mut rev, rid, &[(PenPhase::Hover, [1800.0, 308.5], unclear, 30 * ms)]);
        let _ = send_pen_s(&mut rev, rid, &[(PenPhase::Hover, [1800.0, 308.5], clear_l, 40 * ms)]);
        let _ = send_pen_s(&mut rev, rid, &[(PenPhase::Hover, [1800.0, 308.5], unclear, 50 * ms)]);
        let _ = drain_ui(&mut rev);
        let _ = send_touch_s(&mut rev, 1, PointerPhase::Down, [1872.9, 344.8], 80 * ms);
        assert!(drain_ui(&mut rev).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
            "clear Left reversal inside same hover remembers Left across unclear move, admitting right rail");

        for (case, hov_id, hov_time) in [
            ("one tick late", (541, 1, content_input::ToolKind::Pen), 30 * ms + 1),
            ("other device", (542, 1, content_input::ToolKind::Pen), 30 * ms),
            ("other contact", (541, 2, content_input::ToolKind::Pen), 30 * ms),
            ("other tool kind", (541, 1, content_input::ToolKind::Eraser), 30 * ms),
        ] {
            let mut f = make_scaled(right_rail);
            let _ = send_pen_s(&mut f, (541, 1, content_input::ToolKind::Pen), &[(PenPhase::Down, [1872.0, 351.5], clear_r, 10 * ms)]);
            let _ = send_pen_s(&mut f, (541, 1, content_input::ToolKind::Pen), &[(PenPhase::Up, [1800.0, 308.5], clear_r, 30 * ms)]);
            let _ = drain_ui(&mut f);
            let _ = send_pen_s(&mut f, hov_id, &[(PenPhase::Hover, [1800.0, 308.5], unclear, hov_time)]);
            let _ = drain_ui(&mut f);
            let _ = send_touch_s(&mut f, 1, PointerPhase::Down, [1872.9, 344.8], 80 * ms);
            assert!(drain_ui(&mut f).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                "{case}: must NOT inherit Right hand; B6 at 333.5 deg escapes unknown sector");
        }

        for teardown in ["cancel", "focus_loss"] {
            let mut f = make_scaled(right_rail);
            let id = (541, 1, content_input::ToolKind::Pen);
            let _ = send_pen_s(&mut f, id, &[(PenPhase::Down, [1872.0, 351.5], clear_r, 10 * ms)]);
            if teardown == "cancel" {
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Cancel, [1800.0, 308.5], clear_r, 30 * ms)]);
            } else {
                let _ = send_pen_s(&mut f, id, &[(PenPhase::Up, [1800.0, 308.5], clear_r, 30 * ms)]);
                let _ = f.send(RouterInput::WindowFocus { focused: false, scale: 2.0, time: InputTimestamp::same(30 * ms) });
                let _ = f.send(RouterInput::WindowFocus { focused: true, scale: 2.0, time: InputTimestamp::same(30 * ms) });
            }
            let _ = drain_ui(&mut f);
            let _ = send_pen_s(&mut f, id, &[(PenPhase::Hover, [1800.0, 308.5], unclear, 30 * ms)]);
            let _ = drain_ui(&mut f);
            let _ = send_touch_s(&mut f, 1, PointerPhase::Down, [1872.9, 344.8], 80 * ms);
            assert!(drain_ui(&mut f).iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                "{teardown}: handoff must be discarded");
        }

        let mut pred = make_scaled(right_rail);
        let pid = (541, 1, content_input::ToolKind::Pen);
        let _ = send_pen_s(&mut pred, pid, &[(PenPhase::Down, [1600.0, 308.5], clear_r, 10 * ms)]);
        let _ = send_pen_s(&mut pred, pid, &[(PenPhase::Up, [1800.0, 308.5], clear_r, 30 * ms)]);
        let pdev = Arc::new(InputDevice::pen(541, Default::default(), Default::default(), 1));
        let pmeta = BatchMeta::new(pdev, 1, content_input::ToolKind::Pen, content_input::SampleFlags::PREDICTED, 30 * ms);
        let psample = Sample { position: [1800.0, 308.5], pressure: 0.0, tilt: clear_l, twist: 0.0, distance: 0.2, time_ns: 30 * ms, phase: PenPhase::Hover, estimate: None };
        for batch in pred.normalizers.entry(1).or_default().normalize_predicted(pmeta, &[psample]) {
            let _ = pred.send(RouterInput::Contact(ContactInput { batch, scale: 2.0, modifiers: KeyModifiers::default(), press_grant: None }));
        }
        let _ = send_pen_s(&mut pred, pid, &[(PenPhase::Hover, [1800.0, 308.5], unclear, 30 * ms)]);
        let _ = drain_ui(&mut pred);
        let _ = send_touch_s(&mut pred, 1, PointerPhase::Down, [1872.9, 344.8], 80 * ms);
        assert!(drain_ui(&mut pred).is_empty(), "predicted batch between Up and Hover does not disturb handoff");
    }
}
