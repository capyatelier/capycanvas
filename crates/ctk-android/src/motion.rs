use content_input::PressButton;
use ctk::{KeyModifiers, MouseButton};
use ctk_runtime::router::{InputTimestamp, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use ctk_runtime::state::{GesturePhase, PinnedPresentation, RuntimeCore};
use std::collections::VecDeque;
use std::sync::Arc;

const ACTION_MASK: i32 = 0xff;
const ACTION_POINTER_INDEX_SHIFT: i32 = 8;
const ACTION_DOWN: i32 = 0;
const ACTION_UP: i32 = 1;
const ACTION_MOVE: i32 = 2;
const ACTION_CANCEL: i32 = 3;
const ACTION_POINTER_DOWN: i32 = 5;
const ACTION_POINTER_UP: i32 = 6;
const ACTION_HOVER_MOVE: i32 = 7;
const ACTION_SCROLL: i32 = 8;
const ACTION_HOVER_ENTER: i32 = 9;
const ACTION_HOVER_EXIT: i32 = 10;
const ACTION_BUTTON_PRESS: i32 = 11;
const ACTION_BUTTON_RELEASE: i32 = 12;
const FLAG_CANCELED: i32 = 0x20;
pub(crate) const CLASSIFICATION_TWO_FINGER_SWIPE: i32 = 3;
pub(crate) const CLASSIFICATION_PINCH: i32 = 5;
const TOOL_TYPE_STYLUS: i32 = 2;
const TOOL_TYPE_MOUSE: i32 = 3;
const TOOL_TYPE_ERASER: i32 = 4;
const TOOL_TYPE_PALM: i32 = 5;
const MOUSE_BUTTONS: [(i32, MouseButton); 5] = [
    (0x01, MouseButton::Primary), (0x02, MouseButton::Secondary), (0x04, MouseButton::Middle), (0x08, MouseButton::Other), (0x10, MouseButton::Other),
];
const PEN_LOWER_BUTTONS: i32 = 0x20 | 0x02;
const PEN_UPPER_BUTTONS: i32 = 0x40;
const PEN_THIRD_BUTTONS: i32 = 0x04;
const META_SHIFT_ON: i32 = 0x1;
const META_ALT_ON: i32 = 0x2;
const META_CTRL_ON: i32 = 0x1000;
const META_META_ON: i32 = 0x10000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Contact {
    Down,
    Move,
    Up,
    Cancel,
    Hover,
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Finger,
    Pen,
    Eraser,
    Mouse,
    Palm,
}

fn acting_pointer(action: i32) -> usize { ((action >> ACTION_POINTER_INDEX_SHIFT) & ACTION_MASK) as usize }

pub(crate) fn contact(action: i32, flags: i32, pointer: usize) -> Option<Contact> {
    let actor = acting_pointer(action) == pointer;
    match action & ACTION_MASK {
        ACTION_DOWN | ACTION_POINTER_DOWN if actor => Some(Contact::Down),
        ACTION_UP | ACTION_POINTER_UP if actor && flags & FLAG_CANCELED != 0 => Some(Contact::Cancel),
        ACTION_UP | ACTION_POINTER_UP if actor => Some(Contact::Up),
        ACTION_MOVE => Some(Contact::Move),
        ACTION_CANCEL => Some(Contact::Cancel),
        ACTION_HOVER_ENTER | ACTION_HOVER_MOVE => Some(Contact::Hover),
        ACTION_HOVER_EXIT => Some(Contact::Leave),
        _ => None,
    }
}

pub(crate) fn mouse_contact(action: i32, flags: i32, pointer: usize) -> Option<Contact> {
    contact(action, flags, pointer).or(matches!(action & ACTION_MASK, ACTION_BUTTON_PRESS | ACTION_BUTTON_RELEASE).then_some(Contact::Move))
}

pub(crate) fn pen_contact(action: i32, flags: i32, pointer: usize, tip_down: bool) -> Option<Contact> {
    contact(action, flags, pointer).or_else(|| {
        matches!(action & ACTION_MASK, ACTION_BUTTON_PRESS | ACTION_BUTTON_RELEASE)
            .then_some(if tip_down { Contact::Move } else { Contact::Hover })
    })
}

pub(crate) fn pen_side_button(action: i32, button_state: i32, held: PressButton) -> PressButton {
    if action & ACTION_MASK == ACTION_HOVER_EXIT { return held; }
    PressButton::pen_side(
        held,
        button_state & PEN_LOWER_BUTTONS != 0,
        button_state & PEN_UPPER_BUTTONS != 0,
        button_state & PEN_THIRD_BUTTONS != 0,
    )
}

pub(crate) fn mouse_buttons(contact: Contact, button_state: i32) -> i32 {
    match contact {
        Contact::Down if button_state & 0x1f == 0 => 0x01,
        Contact::Cancel | Contact::Leave => 0,
        _ => button_state & 0x1f,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mouse_inputs(
    held: &mut i32,
    contact: Contact,
    buttons: i32,
    path: &[([f32; 2], u64)],
    scale: f32,
    modifiers: KeyModifiers,
    mut emit: impl FnMut(RouterInput),
) {
    let Some(&(_, time_ns)) = path.last() else { return };
    let time = InputTimestamp::same(time_ns);
    match contact {
        Contact::Cancel => {
            *held = 0;
            emit(RouterInput::PointerCancel { scale, time });
        }
        Contact::Leave => {
            *held = 0;
            emit(RouterInput::PointerLeave { scale, time_ns });
        }
        _ => {
            let drawn = if *held == 0 { &path[path.len() - 1..] } else { path };
            for &(position_logical, time_ns) in drawn {
                emit(RouterInput::PointerMove { buttons: None, position_logical, scale, modifiers, time: InputTimestamp::same(time_ns) });
            }
            let previous = std::mem::replace(held, buttons);
            for &(bit, button) in &MOUSE_BUTTONS {
                if (previous ^ buttons) & bit != 0 {
                    emit(RouterInput::PointerButton { button, pressed: buttons & bit != 0, scale, modifiers, press_grant: None, time });
                }
            }
        }
    }
}

pub(crate) fn is_trackpad_gesture(classification: i32) -> bool {
    matches!(classification, CLASSIFICATION_TWO_FINGER_SWIPE | CLASSIFICATION_PINCH)
}

pub(crate) fn rotation_matches(event_rotation: i32, published_rotation: u32) -> bool {
    u32::try_from(event_rotation).is_ok_and(|rotation| rotation == published_rotation)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TrackpadSample {
    pub(crate) scroll_logical: [f32; 2],
    pub(crate) pinch_factor: f32,
    pub(crate) time_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TrackpadMode {
    PinchPending,
    Pinch([f32; 2], f32),
    PinchDone,
    Swipe([f32; 2]),
}

#[derive(Default)]
pub(crate) struct AndroidTrackpadGesture { mode: Option<TrackpadMode> }

impl AndroidTrackpadGesture {
    pub(crate) fn is_active(&self) -> bool { self.mode.is_some() }
    pub(crate) fn reset(&mut self) { self.mode = None; }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self, classification: i32, action: i32, flags: i32, anchor: [f32; 2], scale_factor: f32,
        modifiers: KeyModifiers, samples: &[TrackpadSample], has_active_touches: bool, receipt_ns: u64,
    ) -> (bool, Vec<RouterInput>) {
        let masked = action & ACTION_MASK;
        let canceled = masked == ACTION_CANCEL || (matches!(masked, ACTION_UP | ACTION_POINTER_UP) && flags & FLAG_CANCELED != 0);
        let last_ns = samples.last().map_or(receipt_ns, |s| s.time_ns.min(receipt_ns));
        let pinch = |phase, origin_logical, gesture_scale, time_ns| RouterInput::Pinch {
            phase, origin_logical, delta_logical: [0.0; 2], scale_factor,
            gesture_scale, rotation_radians: 0.0, time_ns, explicit_end: true,
        };
        let mut out = Vec::new();
        if !is_trackpad_gesture(classification) {
            if self.mode == Some(TrackpadMode::PinchDone) && matches!(masked, ACTION_UP | ACTION_CANCEL) {
                self.mode = None;
                return (true, out);
            }
            if matches!(masked, ACTION_DOWN | ACTION_CANCEL)
                && let Some(TrackpadMode::Pinch(_, scale)) = self.mode.take()
            {
                out.push(pinch(GesturePhase::Cancel, None, Some(scale), last_ns));
            }
            return (false, out);
        }
        let is_pinch = classification == CLASSIFICATION_PINCH;
        match self.mode {
            Some(TrackpadMode::Pinch(_, scale)) if !is_pinch => {
                out.push(pinch(GesturePhase::Cancel, None, Some(scale), last_ns));
                self.mode = None;
            }
            Some(TrackpadMode::Swipe(_)) if is_pinch => self.mode = None,
            Some(TrackpadMode::PinchPending | TrackpadMode::PinchDone) if !is_pinch => self.mode = None,
            _ => {}
        }
        if self.mode.is_none() && has_active_touches {
            out.push(RouterInput::TouchCancelAll { scale: scale_factor, time: InputTimestamp::new(last_ns, receipt_ns) });
        }
        if is_pinch {
            match masked {
                ACTION_DOWN => self.mode = Some(TrackpadMode::PinchPending),
                ACTION_POINTER_DOWN | ACTION_MOVE if self.mode != Some(TrackpadMode::PinchDone) => {
                    if !matches!(self.mode, Some(TrackpadMode::Pinch(..))) {
                        self.mode = Some(TrackpadMode::Pinch(anchor, 1.0));
                        let t = if masked == ACTION_MOVE { samples.first().map_or(last_ns, |s| s.time_ns.min(receipt_ns)) } else { last_ns };
                        out.push(pinch(GesturePhase::Begin, Some(anchor), Some(1.0), t));
                    }
                    if masked == ACTION_MOVE && let Some(TrackpadMode::Pinch(origin, scale)) = &mut self.mode {
                        for s in samples.iter().filter(|s| s.pinch_factor.is_finite() && s.pinch_factor > 0.0) {
                            *scale = (*scale * s.pinch_factor).max(0.01);
                            out.push(pinch(GesturePhase::Update, Some(*origin), Some(*scale), s.time_ns.min(receipt_ns)));
                        }
                    }
                }
                ACTION_POINTER_UP | ACTION_UP | ACTION_CANCEL => {
                    if let Some(TrackpadMode::Pinch(origin, scale)) = self.mode {
                        out.push(pinch(if canceled { GesturePhase::Cancel } else { GesturePhase::End }, Some(origin), Some(scale), last_ns));
                        self.mode = Some(TrackpadMode::PinchDone);
                    }
                    if matches!(masked, ACTION_UP | ACTION_CANCEL) { self.mode = None; }
                }
                _ => {}
            }
        } else {
            let scroll = |origin, delta, phase, time_ns| RouterInput::Scroll {
                position_logical: Some(origin), scale: scale_factor, modifiers, time_ns,
                motion: ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels(delta), phase, host_momentum: false },
            };
            match masked {
                ACTION_DOWN => self.mode = Some(TrackpadMode::Swipe(anchor)),
                ACTION_MOVE => {
                    let TrackpadMode::Swipe(origin) = *self.mode.get_or_insert(TrackpadMode::Swipe(anchor)) else { unreachable!() };
                    for s in samples.iter().filter(|s| s.scroll_logical.iter().all(|v| v.is_finite()) && s.scroll_logical != [0.0; 2]) {
                        out.push(scroll(origin, s.scroll_logical, ScrollPhase::Update, s.time_ns.min(receipt_ns)));
                    }
                }
                ACTION_UP | ACTION_CANCEL => {
                    if let Some(TrackpadMode::Swipe(origin)) = self.mode.take() {
                        out.push(scroll(origin, [0.0; 2], if canceled { ScrollPhase::Cancel } else { ScrollPhase::End }, last_ns));
                    }
                }
                _ => {}
            }
        }
        (true, out)
    }
}

pub(crate) fn wheel(action: i32, [horizontal, vertical]: [f32; 2]) -> Option<ScrollMotion> {
    (action & ACTION_MASK == ACTION_SCROLL).then(|| ScrollMotion::wheel([(horizontal * 120.0).round() as i32, (-vertical * 120.0).round() as i32]))
}

pub(crate) fn finger_samples(
    action: i32,
    flags: i32,
    pointers: impl IntoIterator<Item = (i32, i32)>,
    samples: impl Fn(usize, Contact) -> Vec<Sample>,
) -> Vec<(i32, ctk::PointerPhase, bool, Sample)> {
    let mut fingers = Vec::new();
    for (pointer, (id, tool_type)) in pointers.into_iter().enumerate() {
        let palm = match tool(tool_type) {
            Tool::Finger => false,
            Tool::Palm => true,
            Tool::Pen | Tool::Eraser | Tool::Mouse => continue,
        };
        let Some(contact) = contact(action, flags, pointer) else { continue };
        let phase = match contact {
            Contact::Hover | Contact::Leave => continue,
            _ if palm => ctk::PointerPhase::Cancel,
            Contact::Down => ctk::PointerPhase::Down,
            Contact::Move => ctk::PointerPhase::Move,
            Contact::Up => ctk::PointerPhase::Up,
            Contact::Cancel => ctk::PointerPhase::Cancel,
        };
        let samples = samples(pointer, contact);
        let samples = if palm { &samples[samples.len().saturating_sub(1)..] } else { &samples[..] };
        fingers.extend(samples.iter().map(|&sample| (id, phase, palm, sample)));
    }
    fingers
}

pub(crate) fn split_finger_frames(scale: f32, items: impl IntoIterator<Item = (ctk_runtime::router::TouchInput, bool)>) -> Vec<RouterInput> {
    let mut groups: Vec<(bool, Vec<ctk_runtime::router::TouchInput>)> = Vec::new();
    for (contact, palm) in items {
        if groups.last().is_some_and(|(p, _)| *p == palm) { groups.last_mut().unwrap().1.push(contact); }
        else { groups.push((palm, vec![contact])); }
    }
    groups.into_iter().map(|(palm, mut contacts)| {
        contacts.sort_by_key(|c| c.time.event_ns);
        if palm { RouterInput::TouchPalmCancel { scale, contacts } } else { RouterInput::Touch { scale, contacts } }
    }).collect()
}

#[cfg(any(test, feature = "test-support"))]
pub fn finger_router_inputs(
    action: i32,
    flags: i32,
    scale: f32,
    pointers: &[(i32, i32, [f32; 2], u64)],
) -> Vec<RouterInput> {
    let items = finger_samples(
        action,
        flags,
        pointers.iter().map(|&(id, tool_type, _, _)| (id, tool_type)),
        |pointer, _| {
            let (_, _, position, time_ns) = pointers[pointer];
            vec![Sample { position, pressure: 1.0, tilt: [0.0; 2], distance: 0.0, time_ns }]
        },
    )
    .into_iter()
    .map(|(slot, phase, palm, sample)| (
        ctk_runtime::router::TouchInput {
            slot,
            phase,
            position_logical: Some(sample.position),
            press_grant: None,
            time: ctk_runtime::router::InputTimestamp::same(sample.time_ns),
        },
        palm,
    ));
    split_finger_frames(scale, items)
}

pub(crate) fn has_press_down(action: i32, button_state: i32, tool_types: impl IntoIterator<Item = i32>) -> bool {
    let kind = action & ACTION_MASK;
    let index = if kind == ACTION_BUTTON_PRESS { 0 } else { acting_pointer(action) };
    let (mut explicit, mut mouse) = (false, false);
    for (i, t) in tool_types.into_iter().enumerate() {
        let t = tool(t);
        if i == index && t != Tool::Palm { explicit = true; }
        if t == Tool::Mouse { mouse = true; }
    }
    (matches!(kind, ACTION_DOWN | ACTION_POINTER_DOWN | ACTION_BUTTON_PRESS) && explicit)
        || (mouse && !matches!(kind, ACTION_CANCEL | ACTION_HOVER_EXIT) && button_state & 0x1f != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JoinedView {
    pub(crate) presence: i32,
    pub(crate) from_panel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MotionOrder {
    pub(crate) time_ns: i64,
    pub(crate) action: i32,
    pub(crate) device_id: i32,
    pub(crate) tool_type: i32,
    pub(crate) pointer_id: i32,
}

impl MotionOrder {
    fn same_pointer(&self, other: &Self) -> bool {
        (self.device_id, self.tool_type, self.pointer_id) == (other.device_id, other.tool_type, other.pointer_id)
    }
}

struct WaitingMotion<E> {
    order: MotionOrder,
    from_panel: bool,
    paired: bool,
    event: E,
    predicted: Option<E>,
}

fn motion_phase(action: i32) -> Option<u8> {
    match action & ACTION_MASK {
        ACTION_BUTTON_RELEASE => Some(0),
        ACTION_HOVER_EXIT => Some(1),
        ACTION_UP | ACTION_POINTER_UP | ACTION_CANCEL => Some(2),
        ACTION_MOVE => Some(3),
        ACTION_DOWN | ACTION_POINTER_DOWN => Some(4),
        ACTION_HOVER_ENTER | ACTION_HOVER_MOVE => Some(5),
        ACTION_BUTTON_PRESS => Some(6),
        ACTION_SCROLL => Some(7),
        _ => None,
    }
}

fn blocked_by<E>(head: &WaitingMotion<E>, other: &VecDeque<(usize, WaitingMotion<E>)>) -> bool {
    let Some(phase) = motion_phase(head.order.action) else { return false };
    other
        .iter()
        .find(|(_, motion)| motion.order.device_id == head.order.device_id)
        .and_then(|(_, motion)| motion_phase(motion.order.action))
        .is_some_and(|other_phase| other_phase < phase)
}

impl<E> WaitingMotion<E> {
    fn is_exit(&self) -> bool { self.order.action & ACTION_MASK == ACTION_HOVER_EXIT }

    fn continues_hover_of(&self, exit: &Self) -> bool {
        exit.is_exit() && self.order.action & ACTION_MASK == ACTION_HOVER_ENTER && !self.paired
            && self.from_panel != exit.from_panel && self.order.same_pointer(&exit.order)
    }

    fn into_events(self) -> impl Iterator<Item = E> { std::iter::once(self.event).chain(self.predicted) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Flushed {
    pub(crate) ready: bool,
    pub(crate) waiting: bool,
}

pub(crate) struct EventQueue<E> {
    shared: Option<Arc<RuntimeCore>>,
    events: Vec<E>,
    waiting: Vec<WaitingMotion<E>>,
    pushed: Vec<(i64, E)>,
    presence: i32,
    cut_ns: Option<i64>,
    awaits_prediction: bool,
}

impl<E> Default for EventQueue<E> {
    fn default() -> Self {
        Self { shared: None, events: Vec::new(), waiting: Vec::new(), pushed: Vec::new(), presence: 0, cut_ns: None, awaits_prediction: false }
    }
}

impl<E> EventQueue<E> {
    pub(crate) fn connect(&mut self, shared: Arc<RuntimeCore>) -> Vec<E> { self.restart(Some(shared)) }
    pub(crate) fn disconnect(&mut self) -> Vec<E> { self.restart(None) }

    fn restart(&mut self, shared: Option<Arc<RuntimeCore>>) -> Vec<E> {
        let Self { mut events, waiting, pushed, .. } = std::mem::replace(self, Self { shared, ..Self::default() });
        events.extend(waiting.into_iter().flat_map(WaitingMotion::into_events));
        events.extend(pushed.into_iter().map(|(_, event)| event));
        events
    }

    pub(crate) fn push(&mut self, event: E) -> bool {
        if self.shared.is_none() { return false; }
        let latest = self.latest_waiting_ns();
        match latest {
            Some(time_ns) => self.pushed.push((time_ns, event)),
            None => self.events.push(event),
        }
        latest.is_none()
    }

    pub(crate) fn push_motion(&mut self, press_down: bool, build: impl FnOnce(Option<PinnedPresentation>) -> E) -> bool {
        self.receive(press_down, build).is_some_and(|event| self.push(event))
    }

    pub(crate) fn join_motion(
        &mut self, view: JoinedView, order: MotionOrder, press_down: bool, build: impl FnOnce(Option<PinnedPresentation>) -> E,
    ) -> bool {
        let Some(event) = self.receive(press_down, build) else { return false };
        let ready = self.presence != view.presence && self.release_all();
        self.presence = view.presence;
        self.awaits_prediction = (order.action & ACTION_MASK) == ACTION_MOVE;
        self.waiting.push(WaitingMotion { order, from_panel: view.from_panel, paired: false, event, predicted: None });
        ready
    }

    pub(crate) fn join_prediction(&mut self, predicted: E) -> Option<E> {
        let awaited = std::mem::take(&mut self.awaits_prediction);
        match self.waiting.last_mut().filter(|_| awaited) {
            Some(parent) => parent.predicted.replace(predicted),
            None => Some(predicted),
        }
    }

    pub(crate) fn refuse_prediction(&mut self) { self.awaits_prediction = false; }

    pub(crate) fn flush(&mut self, presence: i32) -> Flushed {
        if self.presence != presence { return Flushed::default(); }
        let ready = self.cut_ns.is_some_and(|cut_ns| self.release_through(cut_ns));
        self.cut_ns = self.latest_waiting_ns();
        Flushed { ready, waiting: self.cut_ns.is_some() }
    }

    pub(crate) fn discard(&mut self, presence: i32) -> (Vec<E>, bool) {
        if self.presence != presence { return (Vec::new(), false); }
        self.cut_ns = None;
        let discarded = self.waiting.drain(..).flat_map(WaitingMotion::into_events).collect();
        (discarded, self.release_pushed(i64::MAX))
    }

    pub(crate) fn take(&mut self) -> Vec<E> { std::mem::take(&mut self.events) }

    fn receive(&self, press_down: bool, build: impl FnOnce(Option<PinnedPresentation>) -> E) -> Option<E> {
        let shared = self.shared.as_ref()?;
        Some(build(press_down.then(|| PinnedPresentation::pin(shared))))
    }

    fn release_all(&mut self) -> bool {
        self.cut_ns = None;
        self.release_through(i64::MAX)
    }

    fn release_through(&mut self, cut_ns: i64) -> bool {
        self.awaits_prediction = false;
        if !self.waiting.is_sorted_by_key(|motion| motion.order.time_ns) {
            self.waiting.sort_by_key(|motion| motion.order.time_ns);
        }
        let mut ready = false;
        while let Some(time_ns) = self.waiting.first().map(|motion| motion.order.time_ns).filter(|time_ns| *time_ns <= cut_ns) {
            let end = self.waiting.partition_point(|motion| motion.order.time_ns <= time_ns);
            self.emit_simultaneous(end);
            self.release_pushed(time_ns);
            ready = true;
        }
        ready
    }

    fn emit_simultaneous(&mut self, end: usize) {
        let first_view = self.waiting[0].from_panel;
        if end <= 1 || self.waiting[1..end].iter().all(|motion| motion.from_panel == first_view) {
            self.events.extend(self.waiting.drain(..end).flat_map(WaitingMotion::into_events));
            return;
        }
        let simultaneous = &mut self.waiting[..end];
        for index in 0..simultaneous.len() {
            if !simultaneous[index].paired
                && let Some(enter) = simultaneous.iter().position(|motion| motion.continues_hover_of(&simultaneous[index]))
            {
                simultaneous[index].paired = true;
                simultaneous[enter].paired = true;
            }
        }
        let (mut main, mut panel) = (VecDeque::new(), VecDeque::new());
        for (receipt, motion) in self.waiting.drain(..end).enumerate() {
            if motion.from_panel {
                panel.push_back((receipt, motion));
            } else {
                main.push_back((receipt, motion));
            }
        }
        let mut emit = |motion: WaitingMotion<E>| {
            if !(motion.paired && motion.is_exit()) {
                self.events.extend(motion.into_events());
            }
        };
        while let (Some((main_receipt, main_head)), Some((panel_receipt, panel_head))) = (main.front(), panel.front()) {
            let main_blocked = blocked_by(main_head, &panel);
            let panel_blocked = blocked_by(panel_head, &main);
            let take_main = if main_receipt < panel_receipt {
                !(main_blocked && !panel_blocked)
            } else {
                panel_blocked && !main_blocked
            };
            let (_, next) = if take_main { main.pop_front() } else { panel.pop_front() }.unwrap();
            emit(next);
        }
        for (_, motion) in main.into_iter().chain(panel) {
            emit(motion);
        }
    }

    fn release_pushed(&mut self, time_ns: i64) -> bool {
        let end = self.pushed.partition_point(|(waits_for_ns, _)| *waits_for_ns <= time_ns);
        self.events.extend(self.pushed.drain(..end).map(|(_, event)| event));
        end > 0
    }

    fn latest_waiting_ns(&self) -> Option<i64> { self.waiting.iter().map(|motion| motion.order.time_ns).max() }
}

pub(crate) fn tool(tool_type: i32) -> Tool {
    match tool_type {
        TOOL_TYPE_STYLUS => Tool::Pen,
        TOOL_TYPE_ERASER => Tool::Eraser,
        TOOL_TYPE_MOUSE => Tool::Mouse,
        TOOL_TYPE_PALM => Tool::Palm,
        _ => Tool::Finger,
    }
}

pub(crate) fn modifiers(meta_state: i32) -> KeyModifiers {
    KeyModifiers {
        ctrl: meta_state & META_CTRL_ON != 0,
        shift: meta_state & META_SHIFT_ON != 0,
        alt: meta_state & META_ALT_ON != 0,
        logo: meta_state & META_META_ON != 0,
        ..KeyModifiers::default()
    }
}

pub(crate) fn tilt_radians(tilt: f32, orientation: f32) -> [f32; 2] {
    let lean = tilt.sin();
    let upright = tilt.cos().max(0.0);
    [(-orientation.sin() * lean).atan2(upright), (orientation.cos() * lean).atan2(upright)]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sample {
    pub(crate) position: [f32; 2],
    pub(crate) pressure: f32,
    pub(crate) tilt: [f32; 2],
    pub(crate) distance: f32,
    pub(crate) time_ns: u64,
}

#[cfg(target_os = "android")]
pub(crate) use event::MotionEvent;

#[cfg(target_os = "android")]
mod event {
    use super::Sample;
    use std::ptr::NonNull;

    const AXIS_DISTANCE: i32 = 24;
    const AXIS_TILT: i32 = 25;
    const AXIS_ORIENTATION: i32 = 8;
    const AXIS_VSCROLL: i32 = 9;
    const AXIS_HSCROLL: i32 = 10;
    const AXIS_GESTURE_SCROLL_X_DISTANCE: i32 = 50;
    const AXIS_GESTURE_SCROLL_Y_DISTANCE: i32 = 51;
    const AXIS_GESTURE_PINCH_SCALE_FACTOR: i32 = 52;

    pub(crate) struct MotionEvent {
        raw: NonNull<ndk_sys::AInputEvent>,
        pub(crate) classification: i32,
        pub(crate) receipt_ns: u64,
        pub(crate) predicted: bool,
        pub(crate) prediction_available: bool,
        pub(crate) display_rotation: i32,
    }

    unsafe impl Send for MotionEvent {}

    impl Drop for MotionEvent {
        fn drop(&mut self) {
            unsafe { ndk_sys::AInputEvent_release(self.raw.as_ptr()) };
        }
    }

    impl MotionEvent {
        pub(crate) fn from_java(
            env: &jni::JNIEnv,
            event: &jni::objects::JObject,
            classification: i32,
            receipt_ns: u64,
            predicted: bool,
            prediction_available: bool,
            display_rotation: i32,
        ) -> Option<Self> {
            let raw = unsafe { ndk_sys::AMotionEvent_fromJava(env.get_native_interface().cast(), event.as_raw().cast()) };
            NonNull::new(raw.cast_mut()).map(|raw| Self { raw, classification, receipt_ns, predicted, prediction_available, display_rotation })
        }

        fn ptr(&self) -> *const ndk_sys::AInputEvent {
            self.raw.as_ptr()
        }

        pub(crate) fn action(&self) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getAction(self.ptr()) }
        }

        pub(crate) fn flags(&self) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getFlags(self.ptr()) }
        }

        pub(crate) fn meta_state(&self) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getMetaState(self.ptr()) }
        }

        pub(crate) fn button_state(&self) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getButtonState(self.ptr()) }
        }

        pub(crate) fn scroll_axes(&self) -> [f32; 2] {
            [AXIS_HSCROLL, AXIS_VSCROLL].map(|axis| unsafe { ndk_sys::AMotionEvent_getAxisValue(self.ptr(), axis, 0) })
        }

        pub(crate) fn device_id(&self) -> i32 {
            unsafe { ndk_sys::AInputEvent_getDeviceId(self.ptr()) }
        }

        pub(crate) fn pointer_count(&self) -> usize {
            unsafe { ndk_sys::AMotionEvent_getPointerCount(self.ptr()) }
        }

        pub(crate) fn pointer_id(&self, pointer: usize) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getPointerId(self.ptr(), pointer) }
        }

        pub(crate) fn tool_type(&self, pointer: usize) -> i32 {
            unsafe { ndk_sys::AMotionEvent_getToolType(self.ptr(), pointer) }
        }

        pub(crate) fn has_press_down(&self) -> bool {
            !super::is_trackpad_gesture(self.classification)
                && super::has_press_down(self.action(), self.button_state(), (0..self.pointer_count()).map(|pointer| self.tool_type(pointer)))
        }

        pub(crate) fn order(&self) -> super::MotionOrder {
            let action = self.action();
            let pointer = super::acting_pointer(action);
            super::MotionOrder {
                time_ns: unsafe { ndk_sys::AMotionEvent_getEventTime(self.ptr()) },
                action: action & super::ACTION_MASK,
                device_id: self.device_id(),
                tool_type: self.tool_type(pointer),
                pointer_id: self.pointer_id(pointer),
            }
        }

        pub(crate) fn history_size(&self) -> usize {
            unsafe { ndk_sys::AMotionEvent_getHistorySize(self.ptr()) }
        }

        pub(crate) fn sample(&self, pointer: usize, history: Option<usize>) -> Sample {
            let event = self.ptr();
            let axis = |axis: i32| match history {
                Some(h) => unsafe { ndk_sys::AMotionEvent_getHistoricalAxisValue(event, axis, pointer, h) },
                None => unsafe { ndk_sys::AMotionEvent_getAxisValue(event, axis, pointer) },
            };
            let (x, y, pressure, time) = match history {
                Some(h) => unsafe {
                    (
                        ndk_sys::AMotionEvent_getHistoricalX(event, pointer, h),
                        ndk_sys::AMotionEvent_getHistoricalY(event, pointer, h),
                        ndk_sys::AMotionEvent_getHistoricalPressure(event, pointer, h),
                        ndk_sys::AMotionEvent_getHistoricalEventTime(event, h),
                    )
                },
                None => unsafe {
                    (
                        ndk_sys::AMotionEvent_getX(event, pointer),
                        ndk_sys::AMotionEvent_getY(event, pointer),
                        ndk_sys::AMotionEvent_getPressure(event, pointer),
                        ndk_sys::AMotionEvent_getEventTime(event),
                    )
                },
            };
            Sample {
                position: [x, y],
                pressure: pressure.clamp(0.0, 1.0),
                tilt: super::tilt_radians(axis(AXIS_TILT), axis(AXIS_ORIENTATION)),
                distance: axis(AXIS_DISTANCE),
                time_ns: time.max(0) as u64,
            }
        }

        pub(crate) fn samples(&self, pointer: usize, contact: super::Contact) -> Vec<Sample> {
            let history = if matches!(contact, super::Contact::Move | super::Contact::Hover) { self.history_size() } else { 0 };
            (0..history).map(Some).chain([None]).map(|h| self.sample(pointer, h)).collect()
        }

        pub(crate) fn trackpad_anchor_logical(&self, scale: f32) -> [f32; 2] {
            let count = self.pointer_count();
            if count == 0 { return [0.0, 0.0]; }
            let sum = (0..count).fold([0.0f32; 2], |acc, p| {
                let pos = self.sample(p, None).position;
                [acc[0] + pos[0], acc[1] + pos[1]]
            });
            let denom = count as f32 * scale.max(f32::EPSILON);
            [sum[0] / denom, sum[1] / denom]
        }

        pub(crate) fn trackpad_samples(&self, scale: f32) -> Vec<super::TrackpadSample> {
            if self.pointer_count() == 0 { return Vec::new(); }
            let (inv, event) = (scale.max(f32::EPSILON).recip(), self.ptr());
            let history = if (self.action() & super::ACTION_MASK) == super::ACTION_MOVE { self.history_size() } else { 0 };
            (0..history).map(Some).chain([None]).map(|h| {
                let axis = |id| unsafe { match h {
                    Some(h) => ndk_sys::AMotionEvent_getHistoricalAxisValue(event, id, 0, h),
                    None => ndk_sys::AMotionEvent_getAxisValue(event, id, 0),
                } };
                let time = unsafe { match h {
                    Some(h) => ndk_sys::AMotionEvent_getHistoricalEventTime(event, h),
                    None => ndk_sys::AMotionEvent_getEventTime(event),
                } };
                super::TrackpadSample {
                    scroll_logical: [axis(AXIS_GESTURE_SCROLL_X_DISTANCE) * inv, axis(AXIS_GESTURE_SCROLL_Y_DISTANCE) * inv],
                    pinch_factor: axis(AXIS_GESTURE_PINCH_SCALE_FACTOR),
                    time_ns: time.max(0) as u64,
                }
            }).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_finger_motion_event_gives_one_frame_every_finger_sample_and_its_history() {
        let at = |x: f32, ms: u64| Sample { position: [x, 300.], pressure: 1., tilt: [0.; 2], distance: 0., time_ns: ms * 1_000_000 };
        let pointers = [(7, 1), (9, 1), (3, TOOL_TYPE_STYLUS)];
        let fingers = finger_samples(ACTION_MOVE, 0, pointers, |pointer, contact| {
            assert_eq!(contact, Contact::Move);
            let x = 100. * pointer as f32;
            vec![at(x, 4), at(x + 1., 8)]
        });
        assert_eq!(fingers.iter().map(|&(slot, phase, palm, sample)| (slot, phase, palm, sample.position[0], sample.time_ns / 1_000_000)).collect::<Vec<_>>(),
            [(7, ctk::PointerPhase::Move, false, 0., 4), (7, ctk::PointerPhase::Move, false, 1., 8), (9, ctk::PointerPhase::Move, false, 100., 4), (9, ctk::PointerPhase::Move, false, 101., 8)]);
        let pointer_down = ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT);
        let down = finger_samples(pointer_down, 0, [(7, 1), (9, 1)], |pointer, _| vec![at(100. * pointer as f32, 12)]);
        assert_eq!(down.iter().map(|&(slot, phase, palm, _)| (slot, phase, palm)).collect::<Vec<_>>(), [(9, ctk::PointerPhase::Down, false)]);
    }

    #[test]
    fn mob_5_a_palm_cancels_its_contact_and_mouse_wheels_and_buttons_convert() {
        let at = |ms: u64| Sample { position: [5., 6.], pressure: 1., tilt: [0.; 2], distance: 0., time_ns: ms * 1_000_000 };
        let palm = finger_samples(ACTION_MOVE, 0, [(7, 1), (8, TOOL_TYPE_PALM)], |_, _| vec![at(1), at(2)]);
        assert_eq!(palm.iter().map(|&(slot, phase, is_palm, sample)| (slot, phase, is_palm, sample.time_ns)).collect::<Vec<_>>(),
            [(7, ctk::PointerPhase::Move, false, 1_000_000), (7, ctk::PointerPhase::Move, false, 2_000_000), (8, ctk::PointerPhase::Cancel, true, 2_000_000)]);
        assert_eq!(wheel(ACTION_SCROLL, [0.0, 1.0]), Some(ScrollMotion::wheel([0, -120])), "a wheel turned away scrolls up");
        assert_eq!(wheel(ACTION_SCROLL, [-0.5, 0.0]), Some(ScrollMotion::wheel([-60, 0])));
        assert_eq!(wheel(ACTION_HOVER_MOVE, [0.0, 1.0]), None);
        assert_eq!(mouse_contact(ACTION_BUTTON_PRESS, 0, 0), Some(Contact::Move));
        assert_eq!(mouse_buttons(Contact::Down, 0), 0x01, "a press without a reported button is the primary button");
        assert_eq!(mouse_buttons(Contact::Move, 0x03), 0x03);
        assert_eq!(mouse_buttons(Contact::Cancel, 0x02), 0);
        let changes = |mut held: i32, next: i32| {
            let mut out = Vec::new();
            mouse_inputs(&mut held, Contact::Move, next, &[([0.0, 0.0], 1)], 1.0, KeyModifiers::default(), |input| {
                if let RouterInput::PointerButton { button, pressed, .. } = input {
                    out.push((button, pressed));
                }
            });
            assert_eq!(held, next);
            out
        };
        assert_eq!(changes(0x01, 0x03), [(MouseButton::Secondary, true)]);
        assert_eq!(changes(0x05, 0x00), [(MouseButton::Primary, false), (MouseButton::Middle, false)]);
    }

    #[test]
    fn a_mouse_drag_passes_through_every_point_the_event_carries() {
        let path = [([1.0, 2.0], 10), ([3.0, 4.0], 12), ([5.0, 6.0], 14)];
        let moves = |buttons: i32, contact| {
            let mut out = Vec::new();
            mouse_inputs(&mut buttons.clone(), contact, buttons, &path, 1.0, KeyModifiers::default(), |input| {
                if let RouterInput::PointerMove { position_logical, time, .. } = input {
                    out.push((position_logical, time.event_ns));
                }
            });
            out
        };
        assert_eq!(moves(0x01, Contact::Move), path);
        assert_eq!(moves(0, Contact::Hover), path[2..], "hovering only needs the newest point");
    }

    #[test]
    fn a_held_pen_side_button_sends_leave_and_routes_button_edges_without_motion() {
        let mut held = PressButton::Primary;
        let mut pen = |action, button_state, tip_down| {
            held = pen_side_button(action, button_state, held);
            (pen_contact(action, 0, 0, tip_down), held)
        };
        assert_eq!(pen(ACTION_HOVER_MOVE, 0, false), (Some(Contact::Hover), PressButton::Primary));
        assert_eq!(pen(ACTION_HOVER_EXIT, 0, false), (Some(Contact::Leave), PressButton::Primary));
        for (state, button) in [(0x20, PressButton::Middle), (0x02, PressButton::Middle), (0x40, PressButton::Secondary), (0x04, PressButton::Other)] {
            assert_eq!(pen(ACTION_BUTTON_PRESS, state, false), (Some(Contact::Hover), button), "{state:#x}");
            assert_eq!(pen(ACTION_HOVER_EXIT, state, false), (Some(Contact::Leave), button), "hover exit is never dropped while held");
            assert_eq!(pen(ACTION_DOWN, state, false), (Some(Contact::Down), button));
            assert_eq!(pen(ACTION_BUTTON_RELEASE, 0, true), (Some(Contact::Move), PressButton::Primary), "stationary release during stroke routes as move");
            assert_eq!(pen(ACTION_BUTTON_PRESS, state, true), (Some(Contact::Move), button), "stationary press during stroke routes as move");
            assert_eq!(pen(ACTION_UP, state, true), (Some(Contact::Up), button));
            assert_eq!(pen(ACTION_HOVER_ENTER, state, false), (Some(Contact::Hover), button));
            assert_eq!(pen(ACTION_BUTTON_RELEASE, 0, false), (Some(Contact::Hover), PressButton::Primary), "stationary hover release routes as hover");
            assert_eq!(pen(ACTION_HOVER_EXIT, state, false), (Some(Contact::Leave), PressButton::Primary));
        }
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x40, false).1, PressButton::Secondary);
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x40 | 0x20, false).1, PressButton::Secondary);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0x40, false).1, PressButton::Secondary);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0, false).1, PressButton::Primary);
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x20, false).1, PressButton::Middle);
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x40 | 0x20, false).1, PressButton::Middle);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0x20, false).1, PressButton::Middle);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0, false).1, PressButton::Primary);
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x40, false).1, PressButton::Secondary);
        assert_eq!(pen(ACTION_BUTTON_PRESS, 0x40 | 0x20, false).1, PressButton::Secondary);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0x20, false).1, PressButton::Middle);
        assert_eq!(pen(ACTION_BUTTON_RELEASE, 0, false).1, PressButton::Primary);
    }

    #[test]
    fn android_actions_map_to_one_contact_per_pointer_and_tilt_leans_toward_the_barrel() {
        let pointer_down_1 = ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT);
        assert_eq!(contact(pointer_down_1, 0, 1), Some(Contact::Down));
        assert_eq!(contact(pointer_down_1, 0, 0), None);
        assert_eq!(contact(ACTION_POINTER_UP, FLAG_CANCELED, 0), Some(Contact::Cancel));
        assert_eq!(contact(ACTION_UP, 0, 0), Some(Contact::Up));
        assert_eq!(contact(ACTION_MOVE, 0, 3), Some(Contact::Move));
        assert_eq!(contact(ACTION_HOVER_ENTER, 0, 0), Some(Contact::Hover));
        assert_eq!(contact(ACTION_HOVER_EXIT, 0, 0), Some(Contact::Leave));
        assert_eq!(tool(TOOL_TYPE_ERASER), Tool::Eraser);
        assert_eq!(tilt_radians(0.0, 1.0), [0.0, 0.0]);
        let [x, y] = tilt_radians(std::f32::consts::FRAC_PI_4, 0.0);
        assert!(x.abs() < 1e-6 && (y - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
    }

    #[test]
    fn android_palm_and_canceled_motion_cases_route_as_rollback_cancellations() {
        use ctk_runtime::router::{ContentTouch, InputRouter, RouterAction, RouterInput, TouchCancelReason};
        use ctk_runtime::state::{CompMsg, CompSender, RuntimeCore, ShellUiSender};
        use std::sync::{Arc, mpsc};

        struct NoopWaker;
        impl ctk_runtime::platform::LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let shared = Arc::new(RuntimeCore::default());
        let (comp_tx, _comp_rx) = mpsc::channel::<CompMsg>();
        let (ui_tx, _ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(
            shared,
            CompSender::new(comp_tx, Arc::new(NoopWaker)),
            ShellUiSender::from_channel(ui_tx),
        );
        let feed = |router: &mut InputRouter, inputs: Vec<RouterInput>| -> Vec<ContentTouch> {
            let mut out = Vec::new();
            for frame in inputs {
                router.handle(frame, |action| {
                    if let RouterAction::ContentTouch(touches) = action {
                        out.extend(touches);
                    }
                });
            }
            out
        };
        let ms = 1_000_000u64;

        let d1 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(7, 1, [300., 300.], 10 * ms)]));
        let d2 = feed(&mut router, finger_router_inputs(ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, 1.0, &[(7, 1, [300., 300.], 12 * ms), (8, 1, [500., 300.], 12 * ms)]));
        assert_eq!((d1.len(), d2.len()), (1, 1));
        let (id7, id8) = (d1[0].id, d2[0].id);

        let moved = feed(&mut router, finger_router_inputs(ACTION_MOVE, 0, 1.0, &[(7, 1, [320., 300.], 16 * ms), (8, 1, [510., 300.], 16 * ms)]));
        assert_eq!(moved.len(), 2);

        let palm = feed(&mut router, finger_router_inputs(ACTION_MOVE, 0, 1.0, &[(7, 1, [330., 300.], 20 * ms), (8, TOOL_TYPE_PALM, [520., 300.], 20 * ms)]));
        assert!(palm.iter().any(|t| t.id == id7 && t.phase == ctk::PointerPhase::Move));
        assert!(palm.iter().any(|t| t.id == id8 && t.phase == ctk::PointerPhase::Cancel && t.cancel_reason == TouchCancelReason::Rollback));

        let canceled_final_up = feed(&mut router, finger_router_inputs(ACTION_UP, FLAG_CANCELED, 1.0, &[(7, 1, [340., 300.], 30 * ms)]));
        assert_eq!(canceled_final_up.len(), 1);
        assert_eq!((canceled_final_up[0].id, canceled_final_up[0].phase, canceled_final_up[0].cancel_reason), (id7, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let p1 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(12, 1, [300., 300.], 35 * ms)]));
        let p2 = feed(&mut router, finger_router_inputs(ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, 1.0, &[(12, 1, [300., 300.], 37 * ms), (13, 1, [500., 300.], 37 * ms)]));
        let flagged_idx1 = feed(&mut router, finger_router_inputs(ACTION_POINTER_UP | (1 << ACTION_POINTER_INDEX_SHIFT), FLAG_CANCELED, 1.0, &[(12, 1, [310., 300.], 42 * ms), (13, 1, [510., 300.], 42 * ms)]));
        assert_eq!(flagged_idx1.len(), 1);
        assert_eq!((flagged_idx1[0].id, flagged_idx1[0].phase, flagged_idx1[0].cancel_reason), (p2[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));
        let survivor_up = feed(&mut router, finger_router_inputs(ACTION_UP, FLAG_CANCELED, 1.0, &[(12, 1, [320., 300.], 46 * ms)]));
        assert_eq!(survivor_up.len(), 1);
        assert_eq!((survivor_up[0].id, survivor_up[0].phase, survivor_up[0].cancel_reason), (p1[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let mp1 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(22, 1, [300., 300.], 47 * ms)]));
        let mp2 = feed(&mut router, finger_router_inputs(ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, 1.0, &[(22, 1, [300., 300.], 47 * ms), (23, 1, [500., 300.], 47 * ms)]));
        let _ = feed(&mut router, finger_router_inputs(ACTION_MOVE, 0, 1.0, &[(22, 1, [330., 300.], 48 * ms), (23, 1, [540., 300.], 48 * ms)]));
        let cancel_first = feed(&mut router, finger_router_inputs(ACTION_POINTER_UP | (1 << ACTION_POINTER_INDEX_SHIFT), FLAG_CANCELED, 1.0, &[(22, 1, [330., 300.], 49 * ms), (23, 1, [540., 300.], 49 * ms)]));
        assert_eq!((cancel_first[0].id, cancel_first[0].phase, cancel_first[0].cancel_reason), (mp2[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::KeepView));
        let cancel_second = feed(&mut router, finger_router_inputs(ACTION_UP, FLAG_CANCELED, 1.0, &[(22, 1, [330., 300.], 49 * ms)]));
        assert_eq!((cancel_second[0].id, cancel_second[0].phase, cancel_second[0].cancel_reason), (mp1[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::KeepView));

        let d3 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(9, 1, [400., 300.], 50 * ms)]));
        let cancel_all = feed(&mut router, finger_router_inputs(ACTION_CANCEL, 0, 1.0, &[(9, 1, [420., 300.], 60 * ms)]));
        assert_eq!(cancel_all.len(), 1);
        assert_eq!((cancel_all[0].id, cancel_all[0].phase, cancel_all[0].cancel_reason), (d3[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let d4 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(10, 1, [400., 300.], 70 * ms)]));
        let up = feed(&mut router, finger_router_inputs(ACTION_UP, 0, 1.0, &[(10, 1, [440., 300.], 80 * ms)]));
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].id, up[0].phase), (d4[0].id, ctk::PointerPhase::Up));

        let d5 = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(11, 1, [400., 300.], 90 * ms)]));
        let replaced = feed(&mut router, finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(11, 1, [450., 300.], 100 * ms)]));
        assert_eq!(replaced.len(), 2);
        assert_eq!((replaced[0].id, replaced[0].phase, replaced[0].cancel_reason), (d5[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));
        assert_eq!(replaced[1].phase, ctk::PointerPhase::Down);
        assert_ne!(replaced[1].id, d5[0].id);
    }

    #[test]
    fn r3_item1_delayed_android_motion_dequeue_classifies_against_enqueue_snapshot_and_disconnect_unpins() {
        use ctk_runtime::platform::LoopWaker;
        use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
        use ctk_runtime::state::{CompSender, ShellUiSender};
        use std::sync::mpsc;

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let ms = 1_000_000u64;
        let shared = Arc::new(RuntimeCore::default());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, _ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(comp_tx, Arc::new(NoopWaker)),
            ShellUiSender::from_channel(ui_tx),
        );

        let sheet = ctk_scene::Rect::new(0.0, 446.0, 390.0, 398.0);
        let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        let _ = hits.push(sheet, true, None);
        let open_regions = hits.build()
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
            .with_surfaces(
                Arc::from([ctk_scene::SurfaceEntry {
                    id: ctk_scene::SurfaceId::session(1),
                    parent: None,
                    preset: ctk_scene::SurfacePreset::BlocksMouseAndFinger,
                    steered_by: ctk_scene::SteerKeys::EMPTY,
                }]),
                8.0,
            );
        shared.ui.publish_presented_hits(1, open_regions.clone());

        let mut queue: EventQueue<(i32, [f32; 2], u64, Option<PinnedPresentation>)> = EventQueue::default();
        let _ = queue.connect(Arc::clone(&shared));

        let down_action = ACTION_DOWN;
        assert!(has_press_down(down_action, 0, [1]));
        assert!(has_press_down(down_action, 0, [TOOL_TYPE_STYLUS]));
        assert!(has_press_down(down_action, 0, [TOOL_TYPE_ERASER]));
        assert!(has_press_down(down_action, 0, [TOOL_TYPE_MOUSE]));
        assert!(has_press_down(ACTION_BUTTON_PRESS, 0x01, [TOOL_TYPE_MOUSE]));
        assert!(has_press_down(ACTION_MOVE, 0x01, [TOOL_TYPE_MOUSE]));
        assert!(!has_press_down(ACTION_MOVE, 0, [TOOL_TYPE_MOUSE]));
        assert!(!has_press_down(down_action, 0, [TOOL_TYPE_PALM]));
        assert!(!has_press_down(ACTION_MOVE, 0, [1]));
        assert!(queue.push_motion(has_press_down(down_action, 0, [1]), |pin| (down_action, [48.0, 434.0], 10 * ms, pin)));
        shared.ui.publish_presented_hits(2, ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(shared.ui.presentation().1, 1, "queued finger Down must pin its press presentation across sheet closure");

        let mut content_phases = Vec::new();
        let mut route_event = |action: i32, pos: [f32; 2], t_ns: u64, pin: Option<PinnedPresentation>| {
            let sample = Sample { position: pos, pressure: 1.0, tilt: [0.0; 2], distance: 0.0, time_ns: t_ns };
            let fingers = finger_samples(action, 0, [(0, 1)], |_, _| vec![sample]);
            let contacts: Vec<_> = fingers
                .into_iter()
                .map(|(slot, phase, _, s)| TouchInput {
                    slot,
                    phase,
                    position_logical: Some(s.position),
                    press_grant: None,
                    time: InputTimestamp::same(s.time_ns),
                })
                .collect();
            if let Some(frame) = RouterInput::touch_frame(1.0, contacts) {
                router.handle_pinned(frame, pin.as_ref().map(PinnedPresentation::snapshot), |act| {
                    if let RouterAction::ContentTouch(items) = act {
                        content_phases.extend(items.into_iter().map(|c| c.phase));
                    }
                });
            }
        };

        for (action, pos, t_ns, pin) in queue.take() {
            route_event(action, pos, t_ns, pin);
        }
        route_event(ACTION_MOVE, [48.0, 494.0], 20 * ms, None);
        route_event(ACTION_UP, [48.0, 494.0], 30 * ms, None);

        assert!(content_phases.is_empty(), "delayed Android Down against closing sheet must emit zero content phases: {content_phases:?}");
        assert_eq!(shared.ui.presentation().1, 2, "delayed Android Down must release its pin after dequeue");

        shared.ui.publish_presented_hits(3, open_regions);
        assert!(queue.push_motion(has_press_down(ACTION_DOWN, 0, [1]), |pin| (ACTION_DOWN, [48.0, 434.0], 40 * ms, pin)));
        shared.ui.publish_presented_hits(4, ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(shared.ui.presentation().1, 3);
        drop(queue.disconnect());
        assert_eq!(shared.ui.presentation().1, 4, "disconnecting with a queued motion must drop its PinnedPresentation and unpin");
    }

    #[test]
    fn api34_trackpad_pinch_and_two_finger_swipe_convert_history_once_and_cancel_provisional_touch() {
        let ms = 1_000_000u64;
        let mods = KeyModifiers::default();
        let mut tp = AndroidTrackpadGesture::default();
        let s = |dx: f32, dy: f32, factor: f32, t_ms: u64| TrackpadSample {
            scroll_logical: [dx, dy], pinch_factor: factor, time_ns: t_ms * ms,
        };

        let (consumed, out) = tp.step(CLASSIFICATION_PINCH, ACTION_DOWN, 0, [100., 200.], 2., mods, &[s(0., 0., 1., 10)], true, 10 * ms);
        assert!(consumed);
        assert!(matches!(out.as_slice(), [RouterInput::TouchCancelAll { scale: 2., .. }]));

        let (consumed, out) = tp.step(CLASSIFICATION_PINCH, ACTION_POINTER_DOWN | (1 << 8), 0, [200., 200.], 2., mods, &[s(0., 0., 1., 12)], false, 12 * ms);
        assert!(consumed);
        assert!(matches!(out.as_slice(), [RouterInput::Pinch {
            phase: GesturePhase::Begin, origin_logical: Some([200., 200.]), gesture_scale: Some(1.0), time_ns, explicit_end: true, ..
        }] if *time_ns == 12 * ms));

        let hist = [s(0., 0., 0.8, 40), s(0., 0., 0.75, 60)];
        let (consumed, out) = tp.step(CLASSIFICATION_PINCH, ACTION_MOVE, 0, [200., 200.], 2., mods, &hist, false, 65 * ms);
        assert!(consumed);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], RouterInput::Pinch { phase: GesturePhase::Update, gesture_scale: Some(g), time_ns, .. } if (g - 0.8).abs() < 1e-6 && time_ns == 40 * ms));
        assert!(matches!(out[1], RouterInput::Pinch { phase: GesturePhase::Update, gesture_scale: Some(g), time_ns, .. } if (g - 0.6).abs() < 1e-6 && time_ns == 60 * ms));

        let (consumed, out) = tp.step(CLASSIFICATION_PINCH, ACTION_POINTER_UP | (1 << 8), 0, [200., 200.], 2., mods, &[s(0., 0., 1., 80)], false, 80 * ms);
        assert!(consumed);
        assert!(matches!(out.as_slice(), [RouterInput::Pinch { phase: GesturePhase::End, gesture_scale: Some(g), time_ns, explicit_end: true, .. }] if (*g - 0.6).abs() < 1e-6 && *time_ns == 80 * ms));
        let (consumed, out) = tp.step(0, ACTION_UP, 0, [200., 200.], 2., mods, &[s(0., 0., 1., 82)], false, 82 * ms);
        assert!(consumed && out.is_empty(), "trailing second virtual finger UP must be swallowed");
        assert!(!tp.is_active());

        let _ = tp.step(CLASSIFICATION_PINCH, ACTION_DOWN, 0, [200., 200.], 2., mods, &[s(0., 0., 1., 100)], false, 100 * ms);
        let _ = tp.step(CLASSIFICATION_PINCH, ACTION_POINTER_DOWN | (1 << 8), 0, [200., 200.], 2., mods, &[s(0., 0., 1., 102)], false, 102 * ms);
        let (_, cancel_out) = tp.step(CLASSIFICATION_PINCH, ACTION_POINTER_UP | (1 << 8), FLAG_CANCELED, [200., 200.], 2., mods, &[s(0., 0., 1., 120)], false, 120 * ms);
        assert!(matches!(cancel_out.as_slice(), [RouterInput::Pinch { phase: GesturePhase::Cancel, .. }]));
        let _ = tp.step(CLASSIFICATION_PINCH, ACTION_UP, 0, [200., 200.], 2., mods, &[s(0., 0., 1., 122)], false, 122 * ms);

        let (consumed, out) = tp.step(CLASSIFICATION_TWO_FINGER_SWIPE, ACTION_DOWN, 0, [150., 250.], 2., mods, &[s(0., 0., 0., 200)], false, 200 * ms);
        assert!(consumed && out.is_empty());
        let (consumed, out) = tp.step(CLASSIFICATION_TWO_FINGER_SWIPE, ACTION_MOVE, 0, [150., 250.], 2., mods, &[s(10., -6., 0., 210), s(5., -4., 0., 220)], false, 225 * ms);
        assert!(consumed && out.len() == 2);
        assert!(matches!(out[0], RouterInput::Scroll {
            position_logical: Some([150., 250.]),
            motion: ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([10., -6.]), phase: ScrollPhase::Update, host_momentum: false },
            time_ns, ..
        } if time_ns == 210 * ms));
        let (consumed, out) = tp.step(CLASSIFICATION_TWO_FINGER_SWIPE, ACTION_UP, 0, [150., 250.], 2., mods, &[s(0., 0., 0., 240)], false, 240 * ms);
        assert!(consumed);
        assert!(matches!(out.as_slice(), [RouterInput::Scroll {
            motion: ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0., 0.]), phase: ScrollPhase::End, host_momentum: false },
            time_ns, ..
        }] if *time_ns == 240 * ms));

        let _ = tp.step(CLASSIFICATION_TWO_FINGER_SWIPE, ACTION_DOWN, 0, [150., 250.], 2., mods, &[s(0., 0., 0., 300)], false, 300 * ms);
        let (consumed, out) = tp.step(CLASSIFICATION_TWO_FINGER_SWIPE, ACTION_CANCEL, 0, [150., 250.], 2., mods, &[s(0., 0., 0., 310)], false, 310 * ms);
        assert!(consumed);
        assert!(matches!(out.as_slice(), [RouterInput::Scroll {
            motion: ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0., 0.]), phase: ScrollPhase::Cancel, host_momentum: false },
            time_ns, ..
        }] if *time_ns == 310 * ms), "cancelled two-finger swipe must emit ScrollPhase::Cancel");
    }

    #[test]
    fn mouse_cancel_during_turn_emits_pointer_cancel_and_never_clicks() {
        use ctk_runtime::platform::LoopWaker;
        use ctk_runtime::router::InputRouter;
        use ctk_runtime::state::{CompSender, ShellUiMsg, ShellUiSender};
        use std::sync::mpsc;

        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

        let shared = Arc::new(RuntimeCore::default());
        let mut hits = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(ctk_scene::Rect::new(0.0, 0.0, 200.0, 120.0), true, None);
        shared.ui.set_hit_regions(hits.build());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(comp_tx, Arc::new(NoopWaker)), ShellUiSender::from_channel(ui_tx));

        let mut held = 0;
        let mods = KeyModifiers::default();
        let send = |router: &mut InputRouter, held: &mut i32, action: i32, flags: i32, raw_buttons: i32, t: u64| {
            let c = mouse_contact(action, flags, 0).expect("mouse contact");
            let b = mouse_buttons(c, raw_buttons);
            let mut content = Vec::new();
            mouse_inputs(held, c, b, &[([80.0, 40.0], t)], 1.0, mods, |input| {
                router.handle(input, |act| content.push(act));
            });
            let phases: Vec<_> = ui_rx.try_iter().filter_map(|m| match m {
                ShellUiMsg::Pointer { phase, .. } => Some(phase),
                _ => None,
            }).collect();
            (phases, content)
        };

        for (name, cancel_action, cancel_flags) in [
            ("ACTION_CANCEL", ACTION_CANCEL, 0),
            ("ACTION_UP+FLAG_CANCELED", ACTION_UP, FLAG_CANCELED),
        ] {
            let (down, _) = send(&mut router, &mut held, ACTION_DOWN, 0, 0x01, 10);
            assert_eq!(down, [ctk::PointerPhase::Down], "{name}: press hits button");
            assert_eq!(held, 0x01);
            let (cancelled, content) = send(&mut router, &mut held, cancel_action, cancel_flags, 0, 20);
            assert_eq!(held, 0, "{name}: mouse_buttons cleared on cancel");
            assert_eq!(cancelled, [ctk::PointerPhase::Cancel], "{name}: cancel must not become Up/click");
            assert!(content.is_empty());
            assert!(!router.has_pointer_capture());
        }
    }

    #[test]
    fn mouse_leave_then_queued_move_with_held_button_pins_scene_before_new_scene_accepts() {
        use ctk_runtime::platform::LoopWaker;
        use ctk_runtime::router::{InputRouter, RouterAction};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
        use std::sync::mpsc;

        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

        let shared = Arc::new(RuntimeCore::default());
        let mut hits1 = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits1.push(ctk_scene::Rect::new(0.0, 0.0, 200.0, 120.0), true, None);
        shared.ui.publish_presented_hits(1, hits1.build());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(comp_tx, Arc::new(NoopWaker)), ShellUiSender::from_channel(ui_tx));
        let mut queue: EventQueue<(i32, i32, Option<PinnedPresentation>)> = EventQueue::default();
        let _ = queue.connect(Arc::clone(&shared));

        let mut held = 0;
        let mods = KeyModifiers::default();
        mouse_inputs(&mut held, Contact::Down, 0x01, &[([260.0, 40.0], 10)], 1.0, mods, |input| {
            router.handle(input, |_| {});
        });
        mouse_inputs(&mut held, Contact::Leave, 0, &[([260.0, 40.0], 20)], 1.0, mods, |input| {
            router.handle(input, |_| {});
        });
        assert_eq!(held, 0, "Leave clears tracked mouse buttons");
        let _ = ui_rx.try_iter().count();

        assert!(queue.push_motion(has_press_down(ACTION_MOVE, 0x01, [TOOL_TYPE_MOUSE]), |pin| (ACTION_MOVE, 0x01, pin)));
        shared.ui.publish_presented_hits(2, ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(shared.ui.presentation().1, 1, "queued mouse Move with held button must pin scene 1 across scene 2 acceptance");

        let mut content = Vec::new();
        for (action, raw_buttons, pin) in queue.take() {
            let c = mouse_contact(action, 0, 0).unwrap();
            let b = mouse_buttons(c, raw_buttons);
            let pinned_snap = pin.as_ref().map(PinnedPresentation::snapshot);
            mouse_inputs(&mut held, c, b, &[([80.0, 40.0], 30)], 1.0, mods, |input| {
                router.handle_pinned(input, pinned_snap, |act| content.push(act));
            });
        }
        assert!(
            !content.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: ctk::PointerPhase::Down, .. })),
            "synthesized Down from queued Move must route against pinned scene 1 button, not scene 2 canvas: {content:?}"
        );
        let ui_phases: Vec<_> = ui_rx.try_iter().filter_map(|m| match m {
            ShellUiMsg::Pointer { phase, .. } => Some(phase),
            _ => None,
        }).collect();
        assert_eq!(ui_phases, [ctk::PointerPhase::Down], "synthesized Down must hit pinned scene 1 button: {ui_phases:?}");
    }

    #[test]
    fn android_ingress_rotation_mismatch_cancels_contacts_leaves_hover_and_keeps_mouse_buttons_synced() {
        use ctk_runtime::platform::LoopWaker;
        use ctk_runtime::router::{InputRouter, RouterAction, TouchCancelReason};
        use ctk_runtime::state::{CompSender, DisplayRotation, PresentedHitSnapshot, ShellLayout, ShellUiSender, SurfaceSize};
        use std::sync::mpsc;

        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

        assert!(rotation_matches(0, 0) && rotation_matches(3, 3));
        assert!(!rotation_matches(1, 0) && !rotation_matches(-1, 0) && !rotation_matches(4, 0));

        let shared = Arc::new(RuntimeCore::default());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, _ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(comp_tx, Arc::new(NoopWaker)), ShellUiSender::from_channel(ui_tx));
        let layout = |epoch, rot| ShellLayout {
            geometry_epoch: epoch,
            display_id: 0,
            rotation: Some(rot),
            size: SurfaceSize::Physical([1080, 2280]),
            scale: 1.0,
            configured: true,
            ..ShellLayout::default()
        };
        let snap = |generation| {
            let mut s = PresentedHitSnapshot::default();
            s.geometry_generation = generation;
            Arc::new(s)
        };
        router.store_layout(layout(1, DisplayRotation::R0), 1, |_| {});

        let mut held_mouse = 0i32;
        let mods = KeyModifiers::default();

        let mut feed_mouse = |router: &mut InputRouter, published_rot: u32, event_rot: i32, action: i32, raw_buttons: i32, pos: [f32; 2], t: u64, pin: Option<&Arc<PresentedHitSnapshot>>| {
            let mut out = Vec::new();
            let c = mouse_contact(action, 0, 0).unwrap();
            let b = mouse_buttons(c, raw_buttons);
            if !rotation_matches(event_rot, published_rot) {
                held_mouse = b;
                if router.has_live_contacts() {
                    router.end_contacts_for_turn(t, |a| out.push(a));
                }
                return out;
            }
            mouse_inputs(&mut held_mouse, c, b, &[(pos, t)], 1.0, mods, |input| router.handle_pinned(input, pin, |a| out.push(a)));
            out
        };

        let s1 = snap(1);
        let hover = feed_mouse(&mut router, 0, 0, ACTION_HOVER_MOVE, 0, [500.0, 500.0], 10, None);
        assert!(hover.iter().any(|a| matches!(a, RouterAction::ContentPointerHover(Some(([500.0, 500.0], _))))));
        let hover_mismatch = feed_mouse(&mut router, 0, 1, ACTION_HOVER_MOVE, 0, [63.0, 556.0], 20, None);
        assert!(hover_mismatch.iter().any(|a| matches!(a, RouterAction::ContentPointerHover(None))), "rotation mismatch must withdraw hover");

        let _ = feed_mouse(&mut router, 0, 0, ACTION_DOWN, 0x01, [500.0, 1017.0], 30, Some(&s1));
        let _ = feed_mouse(&mut router, 0, 0, ACTION_MOVE, 0x01, [556.0, 1017.0], 40, None);
        let mismatch = feed_mouse(&mut router, 0, 1, ACTION_MOVE, 0x01, [63.0, 556.0], 50, None);
        assert!(
            mismatch.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: ctk::PointerPhase::Cancel, position_physical, .. } if *position_physical == [556.0, 1017.0])),
            "mismatch must cancel held mouse at last good point (556,1017), not (63,556): {mismatch:?}",
        );
        assert!(feed_mouse(&mut router, 0, 1, ACTION_CANCEL, 0, [63.0, 556.0], 60, None).is_empty());

        router.store_layout(layout(2, DisplayRotation::R90), 70, |_| {});
        let s2 = snap(2);
        let next_down = feed_mouse(&mut router, 1, 1, ACTION_DOWN, 0x01, [300.0, 300.0], 80, Some(&s2));
        assert!(next_down.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: ctk::PointerPhase::Down, .. })), "next press after mismatch cancel must draw normally");
        let _ = feed_mouse(&mut router, 1, 1, ACTION_UP, 0, [300.0, 300.0], 90, None);

        let down_touch = finger_router_inputs(ACTION_DOWN, 0, 1.0, &[(0, 1, [556.0, 1017.0], 100)]).pop().unwrap();
        router.handle_pinned(down_touch, Some(&s2), |_| {});
        let mut touch_mismatch = Vec::new();
        assert!(!rotation_matches(3, 1));
        router.end_contacts_for_turn(110, |a| touch_mismatch.push(a));
        let cancels: Vec<_> = touch_mismatch.iter().flat_map(|a| match a {
            RouterAction::ContentTouch(v) => v.clone(),
            _ => Vec::new(),
        }).collect();
        assert_eq!(cancels.len(), 1);
        assert_eq!((cancels[0].phase, cancels[0].cancel_reason, cancels[0].position_physical), (ctk::PointerPhase::Cancel, TouchCancelReason::Turn, [556.0, 1017.0]));
    }

    mod joined_windows {
        use super::super::*;
        use content_input::{BatchKind, BatchMeta, ContactNormalizer, InputDevice, PenPhase};
        use ctk_runtime::platform::LoopWaker;
        use ctk_runtime::router::{ContactInput, InputRouter, RouterAction};
        use ctk_runtime::state::{CompSender, PresentedPalm, ShellLayout, ShellUiMsg, ShellUiSender, SurfaceSize};
        use ctk_scene::{CornerCurve, HitRegionBuilder, HitTestRegions, Rect};
        use std::collections::HashSet;
        use std::sync::mpsc;

        const MS: u64 = 1_000_000;
        const TOOL_TYPE_FINGER: i32 = 1;
        const FILE_DROP: i32 = -1;
        const MAIN: JoinedView = JoinedView { presence: 1, from_panel: false };
        const PANEL: JoinedView = JoinedView { presence: 1, from_panel: true };

        #[derive(Clone, Copy, Debug, PartialEq)]
        struct Pointer {
            id: i32,
            tool_type: i32,
            position: [f32; 2],
        }

        #[derive(Clone, Copy, Debug, PartialEq)]
        struct Event {
            view: JoinedView,
            device_id: i32,
            pointers: [Pointer; 4],
            pointer_count: usize,
            action: i32,
            flags: i32,
            button_state: Option<i32>,
            time_ms: u64,
            receipt_ms: u64,
            display_rotation: i32,
            predicted: bool,
        }

        fn pointer(id: i32, tool_type: i32, position: [f32; 2]) -> Pointer {
            Pointer { id, tool_type, position }
        }

        fn multi_event(view: JoinedView, device_id: i32, action: i32, pointers: &[Pointer], time_ms: u64) -> Event {
            assert!(!pointers.is_empty() && pointers.len() <= 4);
            let mut slots = [Pointer { id: 0, tool_type: TOOL_TYPE_FINGER, position: [0.0; 2] }; 4];
            slots[..pointers.len()].copy_from_slice(pointers);
            Event {
                view,
                device_id,
                pointers: slots,
                pointer_count: pointers.len(),
                action,
                flags: 0,
                button_state: None,
                time_ms,
                receipt_ms: time_ms + 2,
                display_rotation: 0,
                predicted: false,
            }
        }

        fn event(view: JoinedView, tool_type: i32, action: i32, position: [f32; 2], time_ms: u64) -> Event {
            multi_event(view, tool_type, action, &[pointer(0, tool_type, position)], time_ms)
        }

        fn pointer_action(action: i32, index: usize) -> i32 {
            action | ((index as i32) << ACTION_POINTER_INDEX_SHIFT)
        }

        impl Event {
            fn active_pointers(&self) -> &[Pointer] { &self.pointers[..self.pointer_count] }

            fn buttons(&self) -> i32 {
                self.button_state.unwrap_or_else(|| i32::from(matches!(self.action & ACTION_MASK, ACTION_DOWN | ACTION_MOVE)))
            }

            fn order(&self) -> MotionOrder {
                let active = self.pointers[acting_pointer(self.action).min(self.pointer_count - 1)];
                order(self.action & ACTION_MASK, self.time_ms, [self.device_id, active.tool_type, active.id])
            }

            fn presses(&self) -> bool {
                has_press_down(self.action, self.buttons(), self.active_pointers().iter().map(|p| p.tool_type))
            }
        }

        fn order(action: i32, time_ms: u64, [device_id, tool_type, pointer_id]: [i32; 3]) -> MotionOrder {
            MotionOrder { time_ns: (time_ms * MS) as i64, action, device_id, tool_type, pointer_id }
        }

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        struct Tablet {
            shared: Arc<RuntimeCore>,
            queue: EventQueue<(Event, Option<PinnedPresentation>)>,
            router: InputRouter,
            ui_rx: mpsc::Receiver<ShellUiMsg>,
            pen: ContactNormalizer,
            pen_button: PressButton,
            mouse_buttons: i32,
            reached: Vec<String>,
        }

        fn size_rail() -> HitTestRegions {
            let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
            builder.push(Rect::new(996.0, 120.0, 44.0, 280.0), true, None);
            let mut regions = builder.build();
            Arc::make_mut(&mut regions.0)[0].live_adjustment = true;
            regions
        }

        fn two_rails() -> HitTestRegions {
            let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
            builder.push(Rect::new(996.0, 120.0, 44.0, 280.0), true, None);
            builder.push(Rect::new(1056.0, 120.0, 44.0, 280.0), true, None);
            let mut regions = builder.build();
            for region in Arc::make_mut(&mut regions.0) {
                region.live_adjustment = true;
            }
            regions
        }

        impl Tablet {
            fn new() -> Self { Self::with_hits(size_rail()) }

            fn with_two_rails() -> Self { Self::with_hits(two_rails()) }

            fn with_hits(hits: HitTestRegions) -> Self {
                let shared = Arc::new(RuntimeCore::default());
                shared.ui.publish_presented_hits(1, hits);
                shared.ui.set_palm(PresentedPalm {
                    policy: ctk::PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                    pen_seen: true,
                });
                let (ui_tx, ui_rx) = mpsc::channel();
                let mut router = InputRouter::new(
                    Arc::clone(&shared),
                    CompSender::new(mpsc::channel().0, Arc::new(NoopWaker)),
                    ShellUiSender::from_channel(ui_tx),
                );
                let layout = ShellLayout { size: SurfaceSize::Physical([1200, 900]), scale: 1.0, configured: true, ..ShellLayout::default() };
                router.store_layout(layout, 0, |_| {});
                let mut queue = EventQueue::default();
                assert!(queue.connect(Arc::clone(&shared)).is_empty());
                Self { shared, queue, router, ui_rx, pen: ContactNormalizer::new(), pen_button: PressButton::Primary, mouse_buttons: 0, reached: Vec::new() }
            }

            fn join(&mut self, event: Event) {
                self.queue.join_motion(event.view, event.order(), event.presses(), |pin| (event, pin));
            }

            fn poll(&mut self, events: &[Event]) {
                for &event in events { self.join(event); }
                self.queue.flush(MAIN.presence);
                self.route_ready();
            }

            fn drop_file(&mut self) -> bool { self.queue.push((event(MAIN, TOOL_TYPE_FINGER, FILE_DROP, [0.0; 2], 0), None)) }

            fn settle(&mut self) -> Vec<String> {
                while self.queue.flush(MAIN.presence).waiting {}
                self.route_ready();
                std::mem::take(&mut self.reached)
            }

            fn in_one_window(&mut self, events: &[Event]) -> Vec<String> {
                for &event in events {
                    assert!(self.queue.push_motion(event.presses(), |pin| (event, pin)));
                }
                self.route_ready();
                std::mem::take(&mut self.reached)
            }

            fn route_ready(&mut self) {
                for (event, pin) in self.queue.take() { self.route(event, pin); }
            }

            fn route(&mut self, event: Event, pin: Option<PinnedPresentation>) {
                if event.action == FILE_DROP {
                    self.reached.push("file drop".to_owned());
                    return;
                }
                let time_ns = event.time_ms * MS;
                let mut inputs = Vec::new();
                for (index, &ptr) in event.active_pointers().iter().enumerate() {
                    match tool(ptr.tool_type) {
                        Tool::Pen | Tool::Eraser => {
                            self.pen_button = pen_side_button(event.action, 0, self.pen_button);
                            let Some(contact) = pen_contact(event.action, event.flags, index, self.pen.is_active()) else { continue };
                            let phase = match contact {
                                Contact::Down => PenPhase::Down,
                                Contact::Move => PenPhase::Move,
                                Contact::Up => PenPhase::Up,
                                Contact::Cancel => PenPhase::Cancel,
                                Contact::Hover | Contact::Leave => PenPhase::Hover,
                            };
                            let id = u64::from(event.device_id.unsigned_abs()).max(1);
                            let device = Arc::new(InputDevice::pen(id, Default::default(), Default::default(), 2));
                            let kind = if tool(ptr.tool_type) == Tool::Eraser {
                                content_input::ToolKind::Eraser
                            } else {
                                content_input::ToolKind::Pen
                            };
                            let meta = BatchMeta::new(device, id, kind, content_input::SampleFlags::MEASURED_TILT, event.receipt_ms * MS);
                            let sample = content_input::Sample {
                                position: ptr.position,
                                pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.5 } else { 0.0 },
                                tilt: [0.35, 0.0],
                                twist: 0.0,
                                distance: 0.0,
                                time_ns,
                                phase,
                                estimate: None,
                            };
                            let batches = match (contact, event.predicted) {
                                (Contact::Leave, _) => {
                                    inputs.push(RouterInput::ContactHoverExit { contact: id, time_ns });
                                    Vec::new()
                                }
                                (_, true) => self.pen.normalize_predicted(meta, &[sample]),
                                (_, false) => self.pen.normalize_real(meta, &[sample]),
                            };
                            inputs.extend(batches.into_iter().map(|batch| {
                                RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: KeyModifiers::default(), press_grant: None })
                            }));
                        }
                        Tool::Mouse => {
                            let Some(contact) = mouse_contact(event.action, event.flags, index) else { continue };
                            let buttons = mouse_buttons(contact, event.buttons());
                            mouse_inputs(&mut self.mouse_buttons, contact, buttons, &[(ptr.position, time_ns)], 1.0, KeyModifiers::default(), |input| inputs.push(input));
                        }
                        Tool::Finger | Tool::Palm => {}
                    }
                }
                let fingers: Vec<_> = event.active_pointers().iter().map(|p| (p.id, p.tool_type, p.position, time_ns)).collect();
                inputs.extend(finger_router_inputs(event.action, event.flags, 1.0, &fingers));
                let mut actions = Vec::new();
                for input in inputs {
                    self.router.handle_pinned(input, pin.as_ref().map(PinnedPresentation::snapshot), |action| actions.push(action));
                }
                self.record(actions);
            }

            fn record(&mut self, actions: Vec<RouterAction>) {
                let mut paper = |phase: &dyn std::fmt::Debug, [x, y]: [f32; 2]| self.reached.push(format!("paper {phase:?} {x} {y}"));
                for action in actions {
                    match action {
                        RouterAction::ContentContact { batch, .. } if batch.kind() == BatchKind::Real => {
                            for sample in batch.samples() { paper(&sample.phase, sample.position); }
                        }
                        RouterAction::ContentTouch(touches) => {
                            for touch in touches { paper(&touch.phase, touch.position_physical); }
                        }
                        RouterAction::ContentPointer { phase, position_physical, .. } => paper(&phase, position_physical),
                        _ => {}
                    }
                }
                for message in self.ui_rx.try_iter() {
                    match message {
                        ShellUiMsg::Pointer { phase, position_logical: [x, y], palm, .. } => {
                            let rollback = if palm.rollback { " rolled back" } else { "" };
                            self.reached.push(format!("slider {phase:?} {x} {y}{rollback}"));
                        }
                        ShellUiMsg::PointerHover { position_logical, .. } => self.reached.push(format!("hover {position_logical:?}")),
                        _ => {}
                    }
                }
            }
        }

        const PRESS_TIMES_MS: [u64; 9] = [10, 20, 50, 100, 120, 140, 190, 230, 260];

        fn three_presses(tool_type: i32) -> [Event; 9] {
            let points = [
                [800.0, 200.0], [825.0, 200.0], [835.0, 200.0],
                [1018.0, 300.0], [1018.0, 250.0], [1018.0, 220.0],
                [850.0, 200.0], [875.0, 200.0], [920.0, 200.0],
            ];
            std::array::from_fn(|index| {
                let view = if (3..6).contains(&index) { PANEL } else { MAIN };
                event(view, tool_type, [ACTION_DOWN, ACTION_MOVE, ACTION_UP][index % 3], points[index], PRESS_TIMES_MS[index])
            })
        }

        type Poll = Vec<usize>;
        type Progress = (usize, [usize; 2]);

        const READ_BY_VIEW: [&[usize]; 2] = [&[0, 1, 2, 6, 7, 8], &[3, 4, 5]];

        fn unread(view: usize, (published, read): Progress) -> &'static [usize] {
            let end = READ_BY_VIEW[view].partition_point(|&index| index < published);
            &READ_BY_VIEW[view][read[view]..end]
        }

        fn drain_views(views: &[usize], (published, read): Progress, drained: &Poll, polls: &mut HashSet<(Poll, Progress)>) {
            let Some((&view, later)) = views.split_first() else {
                polls.insert((drained.clone(), (published, read)));
                return;
            };
            for published in published..=9 {
                let fresh = unread(view, (published, read));
                let mut read = read;
                read[view] += fresh.len();
                drain_views(later, (published, read), &[drained, fresh].concat(), polls);
            }
        }

        fn enumerate_schedules(progress: Progress, polls: &mut Vec<Poll>, schedules: &mut HashSet<Vec<Poll>>) {
            let (published, read) = progress;
            if read == [6, 3] {
                schedules.insert(polls.clone());
                return;
            }
            let mut next = HashSet::new();
            for published in published..=9 {
                let ready: Vec<usize> = (0..2).filter(|&view| !unread(view, (published, read)).is_empty()).collect();
                if !ready.is_empty() {
                    drain_views(&ready, (published, read), &Poll::new(), &mut next);
                    drain_views(&ready.into_iter().rev().collect::<Vec<_>>(), (published, read), &Poll::new(), &mut next);
                } else if polls.last().is_some_and(|last| !last.is_empty()) {
                    next.insert((Poll::new(), (published, read)));
                }
            }
            for (poll, progress) in next {
                polls.push(poll);
                enumerate_schedules(progress, polls, schedules);
                polls.pop();
            }
        }

        #[test]
        fn every_delivery_schedule_of_two_windows_comes_out_in_event_order() {
            let mut schedules = HashSet::new();
            enumerate_schedules((0, [0, 0]), &mut Vec::new(), &mut schedules);
            assert_eq!(schedules.len(), 11_961);
            let shared = Arc::new(RuntimeCore::default());
            for schedule in &schedules {
                let mut queue = EventQueue::default();
                let _ = queue.connect(Arc::clone(&shared));
                let mut ready = Vec::new();
                for poll in schedule.iter().chain([&Poll::new()]) {
                    for &index in poll {
                        let view = if READ_BY_VIEW[1].contains(&index) { PANEL } else { MAIN };
                        let action = [ACTION_DOWN, ACTION_MOVE, ACTION_UP][index % 3];
                        assert!(!queue.join_motion(view, order(action, PRESS_TIMES_MS[index], [2, 2, 0]), false, |_| index));
                    }
                    queue.flush(MAIN.presence);
                    ready.extend(queue.take());
                }
                assert_eq!(ready, [0, 1, 2, 3, 4, 5, 6, 7, 8], "{schedule:?}");
            }
        }

        #[test]
        fn three_presses_across_two_windows_stay_two_strokes_with_a_slider_drag_between() {
            for tool_type in [TOOL_TYPE_STYLUS, TOOL_TYPE_FINGER, TOOL_TYPE_MOUSE] {
                let events = three_presses(tool_type);
                let mut tablet = Tablet::new();
                tablet.join(events[0]);
                tablet.join(events[1]);
                let predicted = (tool_type == TOOL_TYPE_STYLUS).then_some(Event { predicted: true, time_ms: 300, ..events[1] });
                if let Some(predicted) = predicted {
                    assert!(tablet.queue.join_prediction((predicted, None)).is_none());
                }
                tablet.queue.flush(MAIN.presence);
                tablet.join(events[2]);
                tablet.join(events[6]);
                tablet.queue.flush(MAIN.presence);
                let first: Vec<Event> = tablet.queue.take().into_iter().map(|(event, pin)| {
                    tablet.route(event, pin);
                    event
                }).collect();
                let own_move: Vec<Event> = [events[0], events[1]].into_iter().chain(predicted).collect();
                assert_eq!(first, own_move, "the prediction follows only its own move");
                tablet.poll(&events[3..6]);
                tablet.poll(&events[7..]);
                let reached = tablet.settle();
                assert_eq!(reached, Tablet::new().in_one_window(&events), "tool {tool_type}");
                let presses: Vec<&str> = reached.iter().map(String::as_str).filter(|line| !line.contains("Move") && !line.contains("over")).collect();
                assert_eq!(presses, [
                    "paper Down 800 200", "paper Up 835 200",
                    "slider Down 1018 300", "slider Up 1018 220",
                    "paper Down 850 200", "paper Up 920 200",
                ], "tool {tool_type}");
            }
        }

        #[test]
        fn a_file_drop_between_the_reads_of_both_windows_keeps_the_slider_drag() {
            let events = three_presses(TOOL_TYPE_STYLUS);
            let (read_first, read_last) = events.split_at(7);
            let mut one_window = Tablet::new();
            let mut expected = one_window.in_one_window(read_first);
            expected.push("file drop".to_owned());
            expected.extend(one_window.in_one_window(read_last));
            assert_eq!(expected.last().map(String::as_str), Some("paper Up 920 200"));
            for frozen in [false, true] {
                let mut tablet = Tablet::new();
                for index in READ_BY_VIEW[0].iter().filter(|index| **index < 7) { tablet.join(events[*index]); }
                if frozen { assert!(tablet.queue.flush(MAIN.presence).waiting); }
                assert!(!tablet.drop_file(), "nothing is ready yet");
                tablet.poll(&events[3..6]);
                tablet.poll(read_last);
                assert_eq!(tablet.settle(), expected, "frozen {frozen}");
            }
        }

        fn pen(view: JoinedView, action: i32, position: [f32; 2], time_ms: u64) -> Event { event(view, TOOL_TYPE_STYLUS, action, position, time_ms) }

        fn finger(action: i32, y: f32, time_ms: u64) -> Event { event(PANEL, TOOL_TYPE_FINGER, action, [1018.0, y], time_ms) }

        #[test]
        fn a_pen_crossing_the_window_edge_keeps_hovering_and_spares_the_held_slider() {
            let before = [
                pen(MAIN, ACTION_HOVER_MOVE, [400.0, 180.0], 10),
                finger(ACTION_DOWN, 300.0, 20),
                finger(ACTION_MOVE, 250.0, 30),
                pen(MAIN, ACTION_HOVER_MOVE, [993.0, 180.0], 40),
            ];
            let exit = pen(MAIN, ACTION_HOVER_EXIT, [993.0, 180.0], 50);
            let enter = pen(PANEL, ACTION_HOVER_ENTER, [997.0, 180.0], 50);
            let exit_back = pen(PANEL, ACTION_HOVER_EXIT, [997.0, 180.0], 70);
            let enter_back = pen(MAIN, ACTION_HOVER_ENTER, [990.0, 180.0], 70);
            let drag = finger(ACTION_MOVE, 235.0, 60);
            let after = [finger(ACTION_MOVE, 220.0, 80), finger(ACTION_UP, 220.0, 90)];
            let one_window: Vec<Event> = before.into_iter().chain([enter, drag, enter_back]).chain(after).collect();
            let expected = Tablet::new().in_one_window(&one_window);
            let drag_lines: Vec<&String> = expected.iter().filter(|line| line.starts_with("slider")).collect();
            assert_eq!(drag_lines, ["slider Down 1018 300", "slider Move 1018 250", "slider Move 1018 235", "slider Move 1018 220", "slider Up 1018 220"]);

            let forwarded: Vec<Event> = before.into_iter().chain([exit, enter, drag]).chain(after).collect();
            assert!(Tablet::new().in_one_window(&forwarded).contains(&"slider Cancel 1018 250 rolled back".to_owned()), "both streams unjoined lose the drag");

            for (there, back) in [([exit, enter], [exit_back, enter_back]), ([enter, exit], [enter_back, exit_back])] {
                let mut tablet = Tablet::new();
                tablet.poll(&before);
                tablet.poll(&there);
                tablet.poll(&[drag]);
                tablet.poll(&back);
                tablet.poll(&after);
                assert_eq!(tablet.settle(), expected);
            }
        }

        #[test]
        fn a_pen_lifted_over_the_other_window_still_keeps_a_palm_off_the_slider() {
            for tool_type in [TOOL_TYPE_STYLUS, TOOL_TYPE_ERASER] {
                let pen = |view, action, position, time_ms| event(view, tool_type, action, position, time_ms);
                let to_paper = (
                    vec![
                        pen(MAIN, ACTION_HOVER_MOVE, [993.0, 180.0], 5),
                        pen(MAIN, ACTION_HOVER_EXIT, [993.0, 180.0], 10),
                        pen(MAIN, ACTION_HOVER_ENTER, [993.0, 180.0], 50),
                        pen(MAIN, ACTION_HOVER_MOVE, [993.0, 180.0], 50),
                        pen(MAIN, ACTION_HOVER_EXIT, [993.0, 180.0], 180),
                    ],
                    vec![
                        pen(PANEL, ACTION_DOWN, [1018.0, 250.0], 10),
                        pen(PANEL, ACTION_MOVE, [993.0, 180.0], 40),
                        pen(PANEL, ACTION_UP, [993.0, 180.0], 50),
                        finger(ACTION_DOWN, 250.0, 65),
                        finger(ACTION_MOVE, 220.0, 90),
                        finger(ACTION_UP, 220.0, 125),
                    ],
                    vec!["slider Down 1018 250", "slider Move 993 180", "slider Up 993 180"],
                );
                let to_panel = (
                    vec![
                        pen(MAIN, ACTION_DOWN, [400.0, 180.0], 10),
                        pen(MAIN, ACTION_MOVE, [997.0, 180.0], 40),
                        pen(MAIN, ACTION_UP, [997.0, 180.0], 50),
                    ],
                    vec![
                        finger(ACTION_DOWN, 300.0, 20),
                        finger(ACTION_MOVE, 250.0, 30),
                        pen(PANEL, ACTION_HOVER_ENTER, [997.0, 180.0], 50),
                        pen(PANEL, ACTION_HOVER_MOVE, [997.0, 180.0], 50),
                        finger(ACTION_MOVE, 220.0, 65),
                        finger(ACTION_UP, 220.0, 90),
                        pen(PANEL, ACTION_HOVER_EXIT, [997.0, 180.0], 180),
                    ],
                    vec!["slider Down 1018 300", "slider Move 1018 250", "slider Cancel 1018 250 rolled back"],
                );
                for (main, panel, expected) in [to_paper, to_panel] {
                    for read_order in [[&main, &panel], [&panel, &main]] {
                        let mut tablet = Tablet::new();
                        tablet.poll(&read_order.map(Vec::as_slice).concat());
                        let slider: Vec<String> = tablet.settle().into_iter().filter(|line| line.starts_with("slider")).collect();
                        assert_eq!(slider, expected, "tool {tool_type}, {:?} read first", read_order[0][0].view);
                    }
                }
            }
        }

        #[test]
        fn each_finger_of_a_touch_split_across_two_windows_ends_on_its_own() {
            let finger_at = |view, pointer_id, action, position, time_ms| {
                multi_event(view, TOOL_TYPE_FINGER, action, &[pointer(pointer_id, TOOL_TYPE_FINGER, position)], time_ms)
            };
            for [paper_id, slider_id] in [[0, 1], [1, 0]] {
                for (action, flags, end) in [(ACTION_UP, 0, "Up"), (ACTION_UP, FLAG_CANCELED, "Cancel"), (ACTION_CANCEL, 0, "Cancel")] {
                    let paper = |action, x, time_ms| finger_at(MAIN, paper_id, action, [x, 200.0], time_ms);
                    let slider = |action, y, time_ms| finger_at(PANEL, slider_id, action, [1018.0, y], time_ms);
                    let ending = |event: Event| Event { action, flags, ..event };
                    let without_moves = |reached: &[String]| reached.iter().filter(|line| !line.contains("Move")).cloned().collect::<Vec<_>>();

                    let mut tablet = Tablet::new();
                    tablet.poll(&[paper(ACTION_DOWN, 800.0, 10), paper(ACTION_MOVE, 830.0, 20)]);
                    tablet.poll(&[slider(ACTION_DOWN, 300.0, 30), paper(ACTION_MOVE, 830.0, 30)]);
                    tablet.poll(&[slider(ACTION_MOVE, 250.0, 40), paper(ACTION_MOVE, 860.0, 40)]);
                    tablet.poll(&[ending(slider(ACTION_UP, 250.0, 50)), paper(ACTION_MOVE, 860.0, 50)]);
                    tablet.poll(&[paper(ACTION_MOVE, 890.0, 60), paper(ACTION_UP, 890.0, 70)]);
                    let reached = tablet.settle();
                    let slider_end = format!("slider {end} 1018 250");
                    assert_eq!(without_moves(&reached), ["paper Down 800 200", "slider Down 1018 300", &slider_end, "paper Up 890 200"]);
                    assert!(reached.contains(&"paper Move 890 200".to_owned()), "{reached:?}");
                    tablet.poll(&[finger_at(PANEL, 0, ACTION_DOWN, [1018.0, 300.0], 1080), finger_at(PANEL, 0, ACTION_UP, [1018.0, 300.0], 1090)]);
                    assert_eq!(tablet.settle(), ["slider Down 1018 300", "slider Up 1018 300"], "a lifted finger ID starts a new press");

                    let mut tablet = Tablet::new();
                    tablet.poll(&[slider(ACTION_DOWN, 300.0, 10), slider(ACTION_MOVE, 280.0, 20)]);
                    tablet.poll(&[slider(ACTION_MOVE, 280.0, 30), paper(ACTION_DOWN, 800.0, 30)]);
                    tablet.poll(&[slider(ACTION_MOVE, 250.0, 40), paper(ACTION_MOVE, 830.0, 40)]);
                    tablet.poll(&[ending(paper(ACTION_UP, 830.0, 50)), slider(ACTION_MOVE, 250.0, 50)]);
                    tablet.poll(&[slider(ACTION_MOVE, 220.0, 60), slider(ACTION_UP, 220.0, 70)]);
                    let reached = tablet.settle();
                    let paper_end = format!("paper {end} 830 200");
                    assert_eq!(without_moves(&reached), ["slider Down 1018 300", "paper Down 800 200", &paper_end, "slider Up 1018 220"]);
                    assert!(reached.contains(&"slider Move 1018 220".to_owned()), "{reached:?}");
                }
            }
        }

        #[test]
        fn a_pen_that_leaves_range_at_the_edge_ends_its_hover_after_the_bounds_changed() {
            let mut tablet = Tablet::new();
            tablet.poll(&[pen(PANEL, ACTION_HOVER_ENTER, [996.0, 180.0], 10)]);
            tablet.poll(&[pen(PANEL, ACTION_HOVER_EXIT, [996.0, 180.0], 20)]);
            assert_eq!(tablet.settle().last().map(String::as_str), Some("hover None"));
            tablet.poll(&[finger(ACTION_DOWN, 220.0, 30), finger(ACTION_MOVE, 260.0, 40), finger(ACTION_UP, 260.0, 50)]);
            assert_eq!(tablet.settle(), ["slider Down 1018 220", "slider Move 1018 260", "slider Up 1018 260"]);
        }

        fn released(motions: &[(JoinedView, i32, u64, [i32; 3], &'static str)]) -> Vec<&'static str> {
            let mut queue = named_queue();
            for &(view, action, time_ms, pointer, name) in motions {
                queue.join_motion(view, order(action, time_ms, pointer), false, |_| name);
            }
            assert!(!queue.push("key"));
            while queue.flush(MAIN.presence).waiting {}
            queue.take()
        }

        #[test]
        fn a_lift_passes_only_simultaneous_hover_of_its_own_pointer_in_the_other_view() {
            let pointer = [2, TOOL_TYPE_STYLUS, 0];
            let enter = (PANEL, ACTION_HOVER_ENTER, 10, pointer, "enter");
            let hover = (PANEL, ACTION_HOVER_MOVE, 10, pointer, "hover");
            for action in [ACTION_UP, ACTION_POINTER_UP, ACTION_CANCEL] {
                let lift = (MAIN, action, 10, pointer, "lift");
                for read in [[enter, hover, lift], [enter, lift, hover], [lift, enter, hover]] {
                    assert_eq!(released(&read), ["lift", "enter", "hover", "key"], "action {action}");
                }
                assert_eq!(released(&[hover, lift]), ["lift", "hover", "key"], "action {action}");
                for same_device in [
                    (PANEL, ACTION_HOVER_ENTER, 10, [2, TOOL_TYPE_ERASER, 0], "enter"),
                    (PANEL, ACTION_HOVER_ENTER, 10, [2, TOOL_TYPE_STYLUS, 1], "enter"),
                    (PANEL, ACTION_MOVE, 10, pointer, "enter"),
                ] {
                    assert_eq!(released(&[same_device, lift]), ["lift", "enter", "key"], "{same_device:?} action {action}");
                }
                for unrelated in [
                    (PANEL, ACTION_HOVER_ENTER, 10, [3, TOOL_TYPE_STYLUS, 0], "enter"),
                    (PANEL, ACTION_HOVER_ENTER, 9, pointer, "enter"),
                    (MAIN, ACTION_HOVER_ENTER, 10, pointer, "enter"),
                ] {
                    assert_eq!(released(&[unrelated, lift]), ["enter", "lift", "key"], "{unrelated:?} action {action}");
                }
            }
        }

        fn interleavings(a: &[Event], b: &[Event]) -> Vec<Vec<Event>> {
            if a.is_empty() { return vec![b.to_vec()]; }
            if b.is_empty() { return vec![a.to_vec()]; }
            let mut out = Vec::new();
            for mut tail in interleavings(&a[1..], b) {
                tail.insert(0, a[0]);
                out.push(tail);
            }
            for mut tail in interleavings(a, &b[1..]) {
                tail.insert(0, b[0]);
                out.push(tail);
            }
            out
        }

        #[test]
        fn a_hover_exit_precedes_the_first_finger_on_the_same_device() {
            let shared_device = 2;
            let dev_pen = |view, action, position, time_ms| {
                multi_event(view, shared_device, action, &[pointer(1, TOOL_TYPE_STYLUS, position)], time_ms)
            };
            let dev_finger = |action, y, time_ms| {
                multi_event(PANEL, shared_device, action, &[pointer(0, TOOL_TYPE_FINGER, [1018.0, y])], time_ms)
            };
            let before = [
                dev_pen(MAIN, ACTION_HOVER_ENTER, [993.0, 180.0], 5),
                dev_pen(MAIN, ACTION_HOVER_MOVE, [993.0, 180.0], 10),
            ];
            let main_50 = [dev_pen(MAIN, ACTION_HOVER_EXIT, [993.0, 180.0], 50)];
            let panel_50 = [dev_finger(ACTION_DOWN, 300.0, 50)];
            let after = [dev_finger(ACTION_MOVE, 250.0, 65), dev_finger(ACTION_UP, 250.0, 90)];
            let direct: Vec<Event> = before.into_iter().chain(main_50).chain(panel_50).chain(after).collect();
            let expected = Tablet::new().in_one_window(&direct);
            let expected_slider: Vec<&str> = expected.iter().map(String::as_str).filter(|line| line.starts_with("slider")).collect();
            assert_eq!(expected_slider, ["slider Down 1018 300", "slider Move 1018 250", "slider Up 1018 250"]);

            let orders = interleavings(&main_50, &panel_50);
            assert_eq!(orders.len(), 2);
            for tied in orders {
                let mut tablet = Tablet::new();
                tablet.poll(&before);
                tablet.poll(&tied);
                tablet.poll(&after);
                let reached = tablet.settle();
                assert_eq!(reached, expected);
                assert!(!reached.iter().any(|line| line.contains("rolled back")), "{reached:?}");
            }
        }

        #[test]
        fn a_pen_hover_waits_for_every_lift_on_its_device() {
            let shared_device = 2;
            let dev_pen = |view, id, action, position, time_ms| {
                multi_event(view, shared_device, action, &[pointer(id, TOOL_TYPE_STYLUS, position)], time_ms)
            };
            let dev_finger = |id, action, y, time_ms| {
                multi_event(PANEL, shared_device, action, &[pointer(id, TOOL_TYPE_FINGER, [1018.0, y])], time_ms)
            };
            let main_hover_50 = |pen_id| [
                dev_pen(MAIN, pen_id, ACTION_HOVER_ENTER, [993.0, 180.0], 50),
                dev_pen(MAIN, pen_id, ACTION_HOVER_MOVE, [993.0, 180.0], 50),
            ];
            let count_paper_hover = |reached: &[String]| {
                reached.iter().filter(|line| line.as_str() == "paper Hover 993 180").count()
            };

            let single_before = [dev_finger(0, ACTION_DOWN, 300.0, 10), dev_finger(0, ACTION_MOVE, 250.0, 20)];
            let single_panel_50 = [dev_finger(0, ACTION_UP, 250.0, 50)];
            let single_main_50 = main_hover_50(1);
            let single_after = [dev_pen(MAIN, 1, ACTION_HOVER_EXIT, [993.0, 180.0], 180)];
            let single_direct: Vec<Event> = single_before.into_iter().chain(single_panel_50).chain(single_main_50).chain(single_after).collect();
            let single_expected = Tablet::new().in_one_window(&single_direct);
            assert_eq!(count_paper_hover(&single_expected), 2);
            assert_eq!(
                single_expected.iter().filter(|line| line.starts_with("slider")).cloned().collect::<Vec<_>>(),
                ["slider Down 1018 300", "slider Move 1018 250", "slider Up 1018 250"],
            );
            let single_orders = interleavings(&single_main_50, &single_panel_50);
            assert_eq!(single_orders.len(), 3);
            for tied in single_orders {
                let mut tablet = Tablet::new();
                tablet.poll(&single_before);
                tablet.poll(&tied);
                tablet.poll(&single_after);
                let reached = tablet.settle();
                assert_eq!(reached, single_expected);
                assert!(!reached.iter().any(|line| line.contains("rolled back")), "{reached:?}");
            }

            let f0_250 = pointer(0, TOOL_TYPE_FINGER, [1018.0, 250.0]);
            let p1_250 = pointer(1, TOOL_TYPE_STYLUS, [1078.0, 250.0]);
            let p1_hover = pointer(1, TOOL_TYPE_STYLUS, [993.0, 180.0]);
            let finger_first_before = [
                dev_finger(0, ACTION_DOWN, 300.0, 5),
                dev_finger(0, ACTION_MOVE, 250.0, 10),
                multi_event(PANEL, shared_device, pointer_action(ACTION_POINTER_DOWN, 1), &[f0_250, p1_250], 20),
                multi_event(PANEL, shared_device, ACTION_MOVE, &[f0_250, p1_hover], 40),
            ];
            let finger_first_panel_50 = [
                multi_event(PANEL, shared_device, pointer_action(ACTION_POINTER_UP, 0), &[f0_250, p1_hover], 50),
                dev_pen(PANEL, 1, ACTION_UP, [993.0, 180.0], 50),
            ];
            let finger_first_main_50 = main_hover_50(1);
            let finger_first_after = [dev_pen(MAIN, 1, ACTION_HOVER_EXIT, [993.0, 180.0], 180)];
            let finger_first_direct: Vec<Event> = finger_first_before
                .into_iter()
                .chain(finger_first_panel_50)
                .chain(finger_first_main_50)
                .chain(finger_first_after)
                .collect();
            let finger_first_expected = Tablet::with_two_rails().in_one_window(&finger_first_direct);
            assert_eq!(count_paper_hover(&finger_first_expected), 2);
            assert!(finger_first_expected.contains(&"slider Up 1018 250".to_owned()));
            assert!(!finger_first_expected.iter().any(|line| line.contains("rolled back")));
            let finger_first_orders = interleavings(&finger_first_main_50, &finger_first_panel_50);
            assert_eq!(finger_first_orders.len(), 6);
            for tied in finger_first_orders {
                let mut tablet = Tablet::with_two_rails();
                tablet.poll(&finger_first_before);
                tablet.poll(&tied);
                tablet.poll(&finger_first_after);
                let reached = tablet.settle();
                assert_eq!(reached, finger_first_expected);
                assert!(!reached.iter().any(|line| line.contains("rolled back")), "{reached:?}");
            }

            let p0_250 = pointer(0, TOOL_TYPE_STYLUS, [1078.0, 250.0]);
            let p0_hover = pointer(0, TOOL_TYPE_STYLUS, [993.0, 180.0]);
            let f1_300 = pointer(1, TOOL_TYPE_FINGER, [1018.0, 300.0]);
            let f1_250 = pointer(1, TOOL_TYPE_FINGER, [1018.0, 250.0]);
            let pen_first_base = [
                dev_pen(PANEL, 0, ACTION_DOWN, [1078.0, 250.0], 5),
                multi_event(PANEL, shared_device, pointer_action(ACTION_POINTER_DOWN, 1), &[p0_250, f1_300], 10),
                multi_event(PANEL, shared_device, ACTION_MOVE, &[p0_250, f1_250], 20),
                multi_event(PANEL, shared_device, ACTION_MOVE, &[p0_hover, f1_250], 40),
            ];
            let pen_first_main_50 = main_hover_50(0);
            let pen_first_after = [dev_pen(MAIN, 0, ACTION_HOVER_EXIT, [993.0, 180.0], 180)];

            let mut pen_at_45_before = pen_first_base.to_vec();
            pen_at_45_before.push(multi_event(PANEL, shared_device, pointer_action(ACTION_POINTER_UP, 0), &[p0_hover, f1_250], 45));
            let pen_at_45_panel_50 = [dev_finger(1, ACTION_UP, 250.0, 50)];
            let pen_at_45_direct: Vec<Event> = pen_at_45_before
                .iter()
                .copied()
                .chain(pen_at_45_panel_50)
                .chain(pen_first_main_50)
                .chain(pen_first_after)
                .collect();
            let pen_at_45_expected = Tablet::with_two_rails().in_one_window(&pen_at_45_direct);
            assert_eq!(count_paper_hover(&pen_at_45_expected), 2);
            assert!(pen_at_45_expected.contains(&"slider Up 1018 250".to_owned()));
            let pen_at_45_orders = interleavings(&pen_first_main_50, &pen_at_45_panel_50);
            assert_eq!(pen_at_45_orders.len(), 3);
            for tied in pen_at_45_orders {
                let mut tablet = Tablet::with_two_rails();
                tablet.poll(&pen_at_45_before);
                tablet.poll(&tied);
                tablet.poll(&pen_first_after);
                let reached = tablet.settle();
                assert_eq!(reached, pen_at_45_expected);
                assert!(!reached.iter().any(|line| line.contains("rolled back")), "{reached:?}");
            }

            let pen_first_panel_50 = [
                multi_event(PANEL, shared_device, pointer_action(ACTION_POINTER_UP, 0), &[p0_hover, f1_250], 50),
                dev_finger(1, ACTION_UP, 250.0, 50),
            ];
            let pen_first_direct: Vec<Event> = pen_first_base
                .into_iter()
                .chain(pen_first_panel_50)
                .chain(pen_first_main_50)
                .chain(pen_first_after)
                .collect();
            let pen_first_expected = Tablet::with_two_rails().in_one_window(&pen_first_direct);
            assert_eq!(count_paper_hover(&pen_first_expected), 2);
            assert!(pen_first_expected.contains(&"slider Up 1018 250".to_owned()));
            let pen_first_orders = interleavings(&pen_first_main_50, &pen_first_panel_50);
            assert_eq!(pen_first_orders.len(), 6);
            for tied in pen_first_orders {
                let mut tablet = Tablet::with_two_rails();
                tablet.poll(&pen_first_base);
                tablet.poll(&tied);
                tablet.poll(&pen_first_after);
                let reached = tablet.settle();
                assert_eq!(reached, pen_first_expected);
                assert!(!reached.iter().any(|line| line.contains("rolled back")), "{reached:?}");
            }

            let shared_cancel_panel_50 = [multi_event(PANEL, shared_device, ACTION_CANCEL, &[f0_250, p1_hover], 50)];
            let other_finger = |action, y, time_ms| {
                multi_event(PANEL, 4, action, &[pointer(0, TOOL_TYPE_FINGER, [1018.0, y])], time_ms)
            };
            let shared_cancel_after = [
                other_finger(ACTION_DOWN, 250.0, 65),
                other_finger(ACTION_MOVE, 220.0, 90),
                other_finger(ACTION_UP, 220.0, 125),
                dev_pen(MAIN, 1, ACTION_HOVER_EXIT, [993.0, 180.0], 180),
            ];
            let shared_cancel_direct: Vec<Event> = finger_first_before
                .into_iter()
                .chain(shared_cancel_panel_50)
                .chain(finger_first_main_50)
                .chain(shared_cancel_after)
                .collect();
            let shared_cancel_expected = Tablet::with_two_rails().in_one_window(&shared_cancel_direct);
            assert_eq!(count_paper_hover(&shared_cancel_expected), 2);
            assert!(!shared_cancel_expected.contains(&"slider Down 1018 250".to_owned()));
            let shared_cancel_orders = interleavings(&finger_first_main_50, &shared_cancel_panel_50);
            assert_eq!(shared_cancel_orders.len(), 3);
            for tied in shared_cancel_orders {
                let mut tablet = Tablet::with_two_rails();
                tablet.poll(&finger_first_before);
                tablet.poll(&tied);
                tablet.poll(&shared_cancel_after);
                let reached = tablet.settle();
                assert_eq!(reached, shared_cancel_expected);
                assert_eq!(count_paper_hover(&reached), 2);
                assert!(!reached.contains(&"slider Down 1018 250".to_owned()), "{reached:?}");
            }
        }

        #[test]
        fn a_mouse_ahead_of_the_pen_lift_keeps_its_place_without_losing_pen_hover() {
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_ENTER, 50, [2, TOOL_TYPE_STYLUS, 1], "pen enter"),
                    (MAIN, ACTION_HOVER_MOVE, 50, [2, TOOL_TYPE_STYLUS, 1], "pen hover"),
                    (PANEL, ACTION_HOVER_ENTER, 50, [3, TOOL_TYPE_MOUSE, 0], "mouse enter"),
                    (PANEL, ACTION_UP, 50, [2, TOOL_TYPE_STYLUS, 1], "pen up"),
                ]),
                ["mouse enter", "pen up", "pen enter", "pen hover", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_ENTER, 50, [3, TOOL_TYPE_MOUSE, 0], "mouse enter"),
                    (PANEL, ACTION_UP, 50, [2, TOOL_TYPE_STYLUS, 1], "pen up"),
                ]),
                ["mouse enter", "pen up", "key"],
            );

            let pen = |view, action, position, time_ms| {
                multi_event(view, 2, action, &[pointer(1, TOOL_TYPE_STYLUS, position)], time_ms)
            };
            let mouse_enter = multi_event(PANEL, 3, ACTION_HOVER_ENTER, &[pointer(0, TOOL_TYPE_MOUSE, [1018.0, 251.0])], 50);
            let palm_finger = |action, y, time_ms| {
                multi_event(PANEL, 4, action, &[pointer(0, TOOL_TYPE_FINGER, [1018.0, y])], time_ms)
            };
            let before = [pen(PANEL, ACTION_DOWN, [1018.0, 300.0], 10)];
            let main_enter = pen(MAIN, ACTION_HOVER_ENTER, [993.0, 180.0], 50);
            let main_hover = pen(MAIN, ACTION_HOVER_MOVE, [993.0, 180.0], 50);
            let panel_up = pen(PANEL, ACTION_UP, [993.0, 180.0], 50);
            let after = [
                palm_finger(ACTION_DOWN, 250.0, 65),
                palm_finger(ACTION_MOVE, 220.0, 90),
                palm_finger(ACTION_UP, 220.0, 115),
                pen(MAIN, ACTION_HOVER_EXIT, [993.0, 180.0], 180),
            ];
            let direct: Vec<Event> = before
                .into_iter()
                .chain([mouse_enter, panel_up, main_enter, main_hover])
                .chain(after)
                .collect();
            let expected = Tablet::new().in_one_window(&direct);

            let mut tablet = Tablet::new();
            tablet.poll(&before);
            tablet.poll(&[main_enter, main_hover, mouse_enter, panel_up]);
            tablet.poll(&after);
            let reached = tablet.settle();
            assert_eq!(reached, expected);
            assert_eq!(reached.iter().filter(|line| line.as_str() == "paper Hover 993 180").count(), 2);
            let slider_lines: Vec<&str> = reached.iter().map(String::as_str).filter(|line| line.starts_with("slider")).collect();
            assert_eq!(slider_lines, ["slider Down 1018 300", "slider Up 993 180"]);
        }

        #[test]
        fn a_late_older_motion_joins_the_frozen_cut_ahead_of_a_drop() {
            let mut queue = named_queue();
            assert!(!queue.join_motion(MAIN, order(ACTION_UP, 50, [2, TOOL_TYPE_STYLUS, 0]), false, |_| "up 50"));
            assert_eq!(queue.flush(1), Flushed { ready: false, waiting: true });
            assert!(!queue.push("drop"));
            assert!(!queue.join_motion(PANEL, order(ACTION_MOVE, 220, [3, TOOL_TYPE_FINGER, 0]), false, |_| "move 220"));
            assert!(!queue.push("key"));
            assert_eq!(queue.join_prediction("prediction"), None);
            assert!(!queue.join_motion(PANEL, order(ACTION_DOWN, 40, [2, TOOL_TYPE_STYLUS, 0]), false, |_| "down 40"));

            assert_eq!(queue.flush(1), Flushed { ready: true, waiting: true });
            assert_eq!(queue.take(), ["down 40", "up 50", "drop"]);
            assert_eq!(queue.flush(1), Flushed { ready: true, waiting: false });
            assert_eq!(queue.take(), ["move 220", "prediction", "key"]);
        }

        #[test]
        fn equal_time_merge_preserves_stability_button_masks_crossing_trackpad_and_split_moves() {
            let dev2 = [2, TOOL_TYPE_STYLUS, 0];
            let dev3 = [3, TOOL_TYPE_MOUSE, 0];

            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_MOVE, 10, dev2, "main hover"),
                    (PANEL, ACTION_HOVER_ENTER, 10, dev2, "panel enter"),
                ]),
                ["main hover", "panel enter", "key"],
            );
            assert_eq!(
                released(&[
                    (PANEL, ACTION_HOVER_ENTER, 10, dev2, "panel enter"),
                    (MAIN, ACTION_HOVER_MOVE, 10, dev2, "main hover"),
                ]),
                ["panel enter", "main hover", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_ENTER, 10, dev2, "d2 enter"),
                    (PANEL, ACTION_HOVER_ENTER, 10, dev3, "d3 enter"),
                    (MAIN, ACTION_UP, 10, dev3, "d3 up"),
                    (PANEL, ACTION_UP, 10, dev2, "d2 up"),
                ]),
                ["d2 enter", "d3 up", "d3 enter", "d2 up", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, 4, 10, dev2, "unknown"),
                    (PANEL, ACTION_UP, 10, dev2, "up"),
                ]),
                ["unknown", "up", "key"],
            );

            assert_eq!(
                released(&[
                    (MAIN, ACTION_SCROLL, 10, dev3, "scroll"),
                    (PANEL, ACTION_BUTTON_PRESS, 10, dev3, "press"),
                ]),
                ["press", "scroll", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_BUTTON_PRESS, 10, dev3, "press"),
                    (PANEL, ACTION_HOVER_MOVE, 10, dev3, "hover"),
                ]),
                ["hover", "press", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_EXIT, 10, dev3, "exit"),
                    (PANEL, ACTION_BUTTON_RELEASE, 10, dev3, "release"),
                ]),
                ["release", "exit", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_ENTER, 10, dev2, "enter"),
                    (PANEL, pointer_action(ACTION_POINTER_UP, 1), 10, [2, TOOL_TYPE_FINGER, 1], "masked up"),
                ]),
                ["masked up", "enter", "key"],
            );

            assert_eq!(
                released(&[
                    (PANEL, ACTION_HOVER_ENTER, 10, dev2, "enter"),
                    (MAIN, ACTION_HOVER_MOVE, 10, dev3, "mouse move"),
                    (MAIN, ACTION_HOVER_EXIT, 10, dev2, "exit"),
                ]),
                ["mouse move", "enter", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_HOVER_MOVE, 10, dev3, "mouse move"),
                    (MAIN, ACTION_HOVER_EXIT, 10, dev2, "exit"),
                    (PANEL, ACTION_HOVER_ENTER, 10, dev2, "enter"),
                ]),
                ["mouse move", "enter", "key"],
            );

            assert_eq!(
                released(&[
                    (MAIN, ACTION_DOWN, 10, dev3, "down"),
                    (MAIN, ACTION_CANCEL, 10, dev3, "cancel"),
                    (MAIN, ACTION_HOVER_MOVE, 10, dev3, "hover"),
                    (PANEL, ACTION_MOVE, 10, dev2, "other"),
                ]),
                ["down", "cancel", "hover", "other", "key"],
            );
            assert_eq!(
                released(&[
                    (MAIN, ACTION_DOWN, 10, dev3, "down"),
                    (MAIN, ACTION_BUTTON_PRESS, 10, dev3, "press"),
                    (MAIN, ACTION_BUTTON_RELEASE, 10, dev3, "release"),
                    (MAIN, ACTION_UP, 10, dev3, "up"),
                ]),
                ["down", "press", "release", "up", "key"],
            );

            assert_eq!(
                released(&[
                    (MAIN, ACTION_MOVE, 10, dev2, "main move"),
                    (MAIN, ACTION_POINTER_UP, 10, [2, TOOL_TYPE_FINGER, 1], "main up"),
                    (PANEL, ACTION_MOVE, 10, [2, TOOL_TYPE_FINGER, 2], "panel move"),
                ]),
                ["main move", "main up", "panel move", "key"],
            );
            assert_eq!(
                released(&[
                    (PANEL, ACTION_MOVE, 10, [2, TOOL_TYPE_FINGER, 2], "panel move"),
                    (MAIN, ACTION_MOVE, 10, dev2, "main move"),
                    (MAIN, ACTION_POINTER_UP, 10, [2, TOOL_TYPE_FINGER, 1], "main up"),
                ]),
                ["panel move", "main move", "main up", "key"],
            );
            assert_eq!(
                released(&[
                    (PANEL, ACTION_MOVE, 10, [2, TOOL_TYPE_FINGER, 2], "panel move"),
                    (MAIN, ACTION_UP, 10, [2, TOOL_TYPE_FINGER, 1], "main up"),
                ]),
                ["main up", "panel move", "key"],
            );

            let mut mouse_tablet = Tablet::new();
            let mouse_ev = |view, action, position, buttons, time_ms| Event {
                button_state: Some(buttons),
                ..multi_event(view, 3, action, &[pointer(0, TOOL_TYPE_MOUSE, position)], time_ms)
            };
            mouse_tablet.poll(&[mouse_ev(MAIN, ACTION_DOWN, [500.0, 200.0], 0x01, 5)]);
            mouse_tablet.poll(&[
                mouse_ev(PANEL, ACTION_BUTTON_PRESS, [1018.0, 250.0], 0x02, 10),
                mouse_ev(MAIN, ACTION_BUTTON_RELEASE, [500.0, 200.0], 0x00, 10),
            ]);
            mouse_tablet.poll(&[mouse_ev(PANEL, ACTION_BUTTON_RELEASE, [1018.0, 250.0], 0x00, 20)]);
            let mouse_reached = mouse_tablet.settle();
            let direct_mouse = Tablet::new().in_one_window(&[
                mouse_ev(MAIN, ACTION_DOWN, [500.0, 200.0], 0x01, 5),
                mouse_ev(MAIN, ACTION_BUTTON_RELEASE, [500.0, 200.0], 0x00, 10),
                mouse_ev(PANEL, ACTION_BUTTON_PRESS, [1018.0, 250.0], 0x02, 10),
                mouse_ev(PANEL, ACTION_BUTTON_RELEASE, [1018.0, 250.0], 0x00, 20),
            ]);
            assert_eq!(mouse_reached, direct_mouse);
            let mouse_presses: Vec<&str> = mouse_reached
                .iter()
                .map(String::as_str)
                .filter(|line| !line.contains("Move") && !line.starts_with("hover"))
                .collect();
            assert_eq!(mouse_presses, ["paper Down 500 200", "paper Up 500 200", "slider Down 1018 250", "slider Up 1018 250"]);
        }

        #[test]
        fn only_one_exit_and_enter_of_the_same_pointer_from_two_views_become_one_hover() {
            let pointer = [2, TOOL_TYPE_STYLUS, 0];
            let exit = (MAIN, ACTION_HOVER_EXIT, 10, pointer, "exit");
            let enter = (PANEL, ACTION_HOVER_ENTER, 10, pointer, "enter");
            assert_eq!(released(&[exit, enter]), ["enter", "key"]);
            assert_eq!(released(&[enter, exit]), ["enter", "key"]);
            assert_eq!(released(&[exit, exit, enter]), ["exit", "enter", "key"], "an enter continues one exit only");
            for unrelated in [
                (PANEL, ACTION_HOVER_ENTER, 10, [3, TOOL_TYPE_STYLUS, 0], "enter"),
                (PANEL, ACTION_HOVER_ENTER, 10, [2, TOOL_TYPE_ERASER, 0], "enter"),
                (PANEL, ACTION_HOVER_ENTER, 10, [2, TOOL_TYPE_STYLUS, 1], "enter"),
                (PANEL, ACTION_HOVER_ENTER, 11, pointer, "enter"),
                (MAIN, ACTION_HOVER_ENTER, 10, pointer, "enter"),
                (PANEL, ACTION_HOVER_MOVE, 10, pointer, "enter"),
            ] {
                assert_eq!(released(&[exit, unrelated]), ["exit", "enter", "key"], "{unrelated:?}");
            }
            let down = (PANEL, ACTION_DOWN, 10, pointer, "down");
            let other = (PANEL, ACTION_DOWN, 10, [3, TOOL_TYPE_FINGER, 0], "other");
            assert_eq!(released(&[other, down, exit]), ["other", "exit", "down", "key"]);
        }

        #[test]
        fn a_late_or_simultaneous_exit_never_ends_the_press_that_follows_it() {
            let drag = [pen(PANEL, ACTION_MOVE, [1018.0, 250.0], 120), pen(PANEL, ACTION_UP, [1018.0, 220.0], 140)];
            let slider = |reached: Vec<String>| reached.into_iter().filter(|line| line.starts_with("slider")).collect::<Vec<_>>();

            let mut late = Tablet::new();
            late.poll(&[pen(MAIN, ACTION_HOVER_MOVE, [850.0, 190.0], 65)]);
            late.poll(&[
                pen(PANEL, ACTION_HOVER_ENTER, [997.0, 250.0], 86),
                pen(PANEL, ACTION_HOVER_EXIT, [1018.0, 300.0], 99),
                pen(PANEL, ACTION_DOWN, [1018.0, 300.0], 100),
            ]);
            late.poll(&[pen(MAIN, ACTION_HOVER_EXIT, [850.0, 190.0], 86)]);
            late.poll(&drag);
            assert_eq!(slider(late.settle()), ["slider Down 1018 300", "slider Move 1018 250", "slider Up 1018 220"]);

            let hover = pen(MAIN, ACTION_HOVER_MOVE, [993.0, 250.0], 65);
            let down = pen(PANEL, ACTION_DOWN, [997.0, 250.0], 100);
            let exit = pen(MAIN, ACTION_HOVER_EXIT, [993.0, 250.0], 100);
            let mut tied = Tablet::new();
            tied.poll(&[hover]);
            tied.poll(&[down, exit]);
            tied.poll(&drag);
            assert_eq!(slider(tied.settle()), ["slider Down 997 250", "slider Move 1018 250", "slider Up 1018 220"]);
        }

        #[test]
        fn a_joined_press_keeps_the_scene_time_and_rotation_it_was_received_with() {
            let mut tablet = Tablet::new();
            let down = Event { display_rotation: 1, receipt_ms: 17, ..finger(ACTION_DOWN, 300.0, 10) };
            tablet.join(down);
            tablet.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(CornerCurve::SQUIRCLE).build());
            assert_eq!(tablet.shared.ui.presentation().1, 1, "waiting input keeps its scene pinned");
            assert_eq!(tablet.queue.flush(MAIN.presence), Flushed { ready: false, waiting: true });
            assert!(tablet.queue.take().is_empty(), "an unrelated wake between the two calls takes nothing");
            assert_eq!(tablet.queue.flush(MAIN.presence), Flushed { ready: true, waiting: false });
            assert_eq!(tablet.queue.flush(MAIN.presence), Flushed::default());
            let (received, pin) = tablet.queue.take().pop().unwrap();
            assert_eq!(received, down);
            tablet.route(received, pin);
            tablet.poll(&[finger(ACTION_MOVE, 250.0, 20), finger(ACTION_UP, 220.0, 30)]);
            assert_eq!(tablet.settle(), ["slider Down 1018 300", "slider Move 1018 250", "slider Up 1018 220"]);
        }

        #[test]
        fn a_press_that_never_reaches_the_ready_queue_releases_its_scene() {
            let discard = |queue: &mut EventQueue<_>| queue.discard(MAIN.presence).0;
            for tear_down in [discard, EventQueue::disconnect] {
                let mut tablet = Tablet::new();
                tablet.join(finger(ACTION_DOWN, 300.0, 10));
                tablet.queue.flush(MAIN.presence);
                tablet.shared.ui.publish_presented_hits(2, HitRegionBuilder::new(CornerCurve::SQUIRCLE).build());
                assert_eq!(tablet.shared.ui.presentation().1, 1);
                assert_eq!(tear_down(&mut tablet.queue).len(), 1);
                assert_eq!(tablet.shared.ui.presentation().1, 2);
            }
        }

        fn named_queue<E>() -> EventQueue<E> {
            let mut queue = EventQueue::default();
            let _ = queue.connect(Arc::new(RuntimeCore::default()));
            queue
        }

        fn stage<E: From<&'static str>>(queue: &mut EventQueue<E>, view: JoinedView, action: i32, time_ms: u64, name: &'static str) -> bool {
            queue.join_motion(view, order(action, time_ms, [1, TOOL_TYPE_FINGER, 0]), false, |_| name.into())
        }

        #[test]
        fn a_prediction_needs_the_move_received_right_before_it() {
            let mut queue = named_queue();
            stage(&mut queue, MAIN, ACTION_DOWN, 10, "down");
            assert_eq!(queue.join_prediction("after down"), Some("after down"));
            stage(&mut queue, MAIN, ACTION_MOVE, 20, "move");
            assert_eq!(queue.join_prediction("first"), None);
            assert_eq!(queue.join_prediction("second"), Some("second"));
            stage(&mut queue, MAIN, ACTION_MOVE, 30, "last");
            queue.refuse_prediction();
            assert_eq!(queue.join_prediction("of an unreadable move"), Some("of an unreadable move"));
            stage(&mut queue, MAIN, ACTION_MOVE, 40, "interrupted");
            assert!(!queue.push("key"));
            assert_eq!(queue.join_prediction("after the key"), None);
            while queue.flush(1).waiting {}
            assert_eq!(queue.join_prediction("too late"), Some("too late"));
            assert_eq!(queue.take(), ["down", "move", "first", "last", "interrupted", "after the key", "key"]);
        }

        #[test]
        fn waiting_motion_belongs_to_one_view_and_ends_with_it() {
            let mut queue = named_queue();
            assert!(!stage(&mut queue, MAIN, ACTION_MOVE, 20, "move"));
            assert_eq!(queue.join_prediction("prediction"), None);
            assert!(queue.flush(1).waiting);
            assert_eq!(queue.disconnect(), ["move", "prediction"], "a disconnect between two flushes hands back everything");
            assert_eq!(queue.flush(1), Flushed::default());
            assert!(!stage(&mut queue, MAIN, ACTION_MOVE, 30, "unheard"));
            assert!(queue.take().is_empty());

            assert!(queue.connect(Arc::new(RuntimeCore::default())).is_empty());
            stage(&mut queue, MAIN, ACTION_UP, 40, "old up");
            assert_eq!(queue.flush(1), Flushed { ready: false, waiting: true }, "a new connection starts without a cut");
            assert!(!queue.push("old key"));
            let successor = JoinedView { presence: 2, from_panel: false };
            assert!(stage(&mut queue, successor, ACTION_DOWN, 50, "new down"), "the next view releases what the old one still held");
            assert_eq!(queue.flush(1), Flushed::default());
            assert_eq!(queue.discard(1), (Vec::new(), false));
            assert_eq!(queue.take(), ["old up", "old key"]);
            assert!(queue.flush(2).waiting);
            assert_eq!(queue.discard(2), (vec!["new down"], false));
            assert_eq!(queue.flush(2), Flushed::default());

            assert!(queue.push_motion(false, |_| "direct"));
            stage(&mut queue, successor, ACTION_MOVE, 60, "discarded");
            assert!(!queue.push("key"));
            assert_eq!(queue.discard(2), (vec!["discarded"], true), "only motion ends with its view");
            assert_eq!(queue.take(), ["direct", "key"]);

            stage(&mut queue, successor, ACTION_MOVE, 70, "move");
            assert!(!queue.push("focus"));
            assert_eq!(queue.disconnect(), ["move", "focus"]);
        }

        #[derive(Debug, PartialEq)]
        enum Input {
            Motion(&'static str),
            Key(ctk::KeyEvent),
        }

        impl From<&'static str> for Input {
            fn from(name: &'static str) -> Self { Self::Motion(name) }
        }

        fn ctrl_z() -> Input {
            const KEYCODE_Z: i32 = 54;
            const META_CTRL_ON: i32 = 0x1000;
            let key = crate::ime::key_event(&mut ctk::ModifierReports::default(), KEYCODE_Z, u32::from('z'), META_CTRL_ON, true, 0);
            Input::Key(key.expect("Ctrl+Z is a key event"))
        }

        #[test]
        fn a_key_waits_behind_every_motion_up_to_the_last_one_read_before_it() {
            for frozen in [false, true] {
                let mut queue = named_queue();
                stage(&mut queue, MAIN, ACTION_UP, 1090, "up");
                if frozen { assert!(queue.flush(1).waiting); }
                assert!(!queue.push(ctrl_z()), "nothing is ready yet");
                stage(&mut queue, PANEL, ACTION_MOVE, 1085, "panel");
                if !frozen { assert_eq!(queue.flush(1), Flushed { ready: false, waiting: true }); }
                assert!(queue.take().is_empty());
                assert_eq!(queue.flush(1), Flushed { ready: true, waiting: false });
                assert_eq!(queue.take(), [Input::Motion("panel"), Input::Motion("up"), ctrl_z()]);
                assert!(queue.push(ctrl_z()), "nothing waits any more");
                assert_eq!(queue.take(), [ctrl_z()]);
            }

            let mut queue = named_queue();
            stage(&mut queue, MAIN, ACTION_MOVE, 20, "first");
            assert!(!queue.push("first key"));
            stage(&mut queue, MAIN, ACTION_MOVE, 30, "second");
            assert!(!queue.push("second key"));
            stage(&mut queue, MAIN, ACTION_MOVE, 40, "third");
            stage(&mut queue, PANEL, ACTION_MOVE, 20, "panel");
            while queue.flush(1).waiting {}
            assert_eq!(queue.take(), ["first", "panel", "first key", "second", "second key", "third"]);
        }
    }
}
