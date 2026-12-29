use content_input::PressButton;
use ctk::{KeyModifiers, MouseButton};
use ctk_runtime::router::{InputTimestamp, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource};
use ctk_runtime::state::{GesturePhase, PinnedPresentation, RuntimeCore};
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
const PEN_UPPER_BUTTONS: i32 = 0x40 | 0x04;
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

pub(crate) fn contact(action: i32, flags: i32, pointer: usize) -> Option<Contact> {
    let actor = ((action >> ACTION_POINTER_INDEX_SHIFT) & ACTION_MASK) as usize == pointer;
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

pub(crate) fn pen_contact(action: i32, flags: i32, pointer: usize, side_button: PressButton) -> Option<Contact> {
    contact(action, flags, pointer).filter(|&contact| contact != Contact::Leave || side_button == PressButton::Primary)
}

pub(crate) fn pen_side_button(action: i32, button_state: i32, held: PressButton) -> PressButton {
    if action & ACTION_MASK == ACTION_HOVER_EXIT { return held; }
    PressButton::pen_side(button_state & PEN_LOWER_BUTTONS != 0, button_state & PEN_UPPER_BUTTONS != 0)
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
) -> Vec<(i32, ctk::PointerPhase, Sample)> {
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
        fingers.extend(samples.iter().map(|&sample| (id, phase, sample)));
    }
    fingers
}

#[cfg(any(test, feature = "test-support"))]
pub fn finger_touch_inputs(
    action: i32,
    flags: i32,
    pointers: &[(i32, i32, [f32; 2], u64)],
) -> Vec<ctk_runtime::router::TouchInput> {
    finger_samples(
        action,
        flags,
        pointers.iter().map(|&(id, tool_type, _, _)| (id, tool_type)),
        |pointer, _| {
            let (_, _, position, time_ns) = pointers[pointer];
            vec![Sample { position, pressure: 1.0, tilt: [0.0; 2], distance: 0.0, time_ns }]
        },
    )
    .into_iter()
    .map(|(slot, phase, sample)| ctk_runtime::router::TouchInput {
        slot,
        phase,
        position_logical: Some(sample.position),
        press_grant: None,
        time: ctk_runtime::router::InputTimestamp::same(sample.time_ns),
    })
    .collect()
}

pub(crate) fn has_press_down(action: i32, button_state: i32, tool_types: impl IntoIterator<Item = i32>) -> bool {
    let kind = action & ACTION_MASK;
    let index = if kind == ACTION_BUTTON_PRESS { 0 } else { ((action >> ACTION_POINTER_INDEX_SHIFT) & ACTION_MASK) as usize };
    let (mut explicit, mut mouse) = (false, false);
    for (i, t) in tool_types.into_iter().enumerate() {
        let t = tool(t);
        if i == index && t != Tool::Palm { explicit = true; }
        if t == Tool::Mouse { mouse = true; }
    }
    (matches!(kind, ACTION_DOWN | ACTION_POINTER_DOWN | ACTION_BUTTON_PRESS) && explicit)
        || (mouse && !matches!(kind, ACTION_CANCEL | ACTION_HOVER_EXIT) && button_state & 0x1f != 0)
}

pub(crate) struct EventQueue<E> { shared: Option<Arc<RuntimeCore>>, events: Vec<E> }

impl<E> Default for EventQueue<E> {
    fn default() -> Self { Self { shared: None, events: Vec::new() } }
}

impl<E> EventQueue<E> {
    pub(crate) fn connect(&mut self, shared: Arc<RuntimeCore>) -> Vec<E> { self.shared = Some(shared); std::mem::take(&mut self.events) }
    pub(crate) fn disconnect(&mut self) -> Vec<E> { self.shared = None; std::mem::take(&mut self.events) }
    pub(crate) fn push(&mut self, event: E) -> bool { self.shared.is_some() && { self.events.push(event); true } }
    pub(crate) fn push_motion(&mut self, finger_down: bool, build: impl FnOnce(Option<PinnedPresentation>) -> E) -> bool {
        let Some(shared) = self.shared.as_ref() else { return false };
        self.events.push(build(finger_down.then(|| PinnedPresentation::pin(shared))));
        true
    }
    pub(crate) fn take(&mut self) -> Vec<E> { std::mem::take(&mut self.events) }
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
            super::has_press_down(self.action(), self.button_state(), (0..self.pointer_count()).map(|pointer| self.tool_type(pointer)))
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
        assert_eq!(fingers.iter().map(|&(slot, phase, sample)| (slot, phase, sample.position[0], sample.time_ns / 1_000_000)).collect::<Vec<_>>(),
            [(7, ctk::PointerPhase::Move, 0., 4), (7, ctk::PointerPhase::Move, 1., 8), (9, ctk::PointerPhase::Move, 100., 4), (9, ctk::PointerPhase::Move, 101., 8)]);
        let pointer_down = ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT);
        let down = finger_samples(pointer_down, 0, [(7, 1), (9, 1)], |pointer, _| vec![at(100. * pointer as f32, 12)]);
        assert_eq!(down.iter().map(|&(slot, phase, _)| (slot, phase)).collect::<Vec<_>>(), [(9, ctk::PointerPhase::Down)]);
    }

    #[test]
    fn mob_5_a_palm_cancels_its_contact_and_mouse_wheels_and_buttons_convert() {
        let at = |ms: u64| Sample { position: [5., 6.], pressure: 1., tilt: [0.; 2], distance: 0., time_ns: ms * 1_000_000 };
        let palm = finger_samples(ACTION_MOVE, 0, [(7, 1), (8, TOOL_TYPE_PALM)], |_, _| vec![at(1), at(2)]);
        assert_eq!(palm.iter().map(|&(slot, phase, sample)| (slot, phase, sample.time_ns)).collect::<Vec<_>>(),
            [(7, ctk::PointerPhase::Move, 1_000_000), (7, ctk::PointerPhase::Move, 2_000_000), (8, ctk::PointerPhase::Cancel, 2_000_000)]);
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
    fn a_held_pen_side_button_survives_the_hover_exit_before_a_touch_and_ends_when_the_pen_leaves() {
        let mut held = PressButton::Primary;
        let mut pen = |action, button_state| {
            held = pen_side_button(action, button_state, held);
            (pen_contact(action, 0, 0, held), held)
        };
        assert_eq!(pen(ACTION_HOVER_MOVE, 0), (Some(Contact::Hover), PressButton::Primary));
        assert_eq!(pen(ACTION_HOVER_EXIT, 0), (Some(Contact::Leave), PressButton::Primary));
        for (state, button) in [(0x20, PressButton::Middle), (0x02, PressButton::Middle), (0x40, PressButton::Secondary), (0x04, PressButton::Secondary)] {
            assert_eq!(pen(ACTION_HOVER_MOVE, state), (Some(Contact::Hover), button), "{state:#x}");
            assert_eq!(pen(ACTION_BUTTON_PRESS, state), (None, button));
            assert_eq!(pen(ACTION_HOVER_EXIT, state), (None, button), "the pen touches down next");
            assert_eq!(pen(ACTION_DOWN, state), (Some(Contact::Down), button));
            assert_eq!(pen(ACTION_UP, state), (Some(Contact::Up), button));
            assert_eq!(pen(ACTION_HOVER_ENTER, state), (Some(Contact::Hover), button));
            assert_eq!(pen(ACTION_BUTTON_RELEASE, 0), (None, PressButton::Primary));
            assert_eq!(pen(ACTION_HOVER_EXIT, state), (Some(Contact::Leave), PressButton::Primary), "the pen leaves range");
        }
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
        use ctk_runtime::router::{ContentTouch, InputRouter, RouterAction, RouterInput, TouchCancelReason, TouchInput};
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
        let feed = |router: &mut InputRouter, contacts: Vec<TouchInput>| -> Vec<ContentTouch> {
            let mut out = Vec::new();
            if let Some(frame) = RouterInput::touch_frame(1.0, contacts) {
                router.handle(frame, |action| {
                    if let RouterAction::ContentTouch(touches) = action {
                        out.extend(touches);
                    }
                });
            }
            out
        };
        let ms = 1_000_000u64;

        let d1 = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(7, 1, [300., 300.], 10 * ms)]));
        let d2 = feed(&mut router, finger_touch_inputs(ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, &[(7, 1, [300., 300.], 12 * ms), (8, 1, [500., 300.], 12 * ms)]));
        assert_eq!((d1.len(), d2.len()), (1, 1));
        let (id7, id8) = (d1[0].id, d2[0].id);

        let moved = feed(&mut router, finger_touch_inputs(ACTION_MOVE, 0, &[(7, 1, [320., 300.], 16 * ms), (8, 1, [510., 300.], 16 * ms)]));
        assert_eq!(moved.len(), 2);

        let palm = feed(&mut router, finger_touch_inputs(ACTION_MOVE, 0, &[(7, 1, [330., 300.], 20 * ms), (8, TOOL_TYPE_PALM, [520., 300.], 20 * ms)]));
        assert!(palm.iter().any(|t| t.id == id7 && t.phase == ctk::PointerPhase::Move));
        assert!(palm.iter().any(|t| t.id == id8 && t.phase == ctk::PointerPhase::Cancel && t.cancel_reason == TouchCancelReason::Rollback));

        let canceled_final_up = feed(&mut router, finger_touch_inputs(ACTION_UP, FLAG_CANCELED, &[(7, 1, [340., 300.], 30 * ms)]));
        assert_eq!(canceled_final_up.len(), 1);
        assert_eq!((canceled_final_up[0].id, canceled_final_up[0].phase, canceled_final_up[0].cancel_reason), (id7, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let p1 = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(12, 1, [300., 300.], 35 * ms)]));
        let p2 = feed(&mut router, finger_touch_inputs(ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, &[(12, 1, [300., 300.], 37 * ms), (13, 1, [500., 300.], 37 * ms)]));
        let flagged_idx1 = feed(&mut router, finger_touch_inputs(ACTION_POINTER_UP | (1 << ACTION_POINTER_INDEX_SHIFT), FLAG_CANCELED, &[(12, 1, [310., 300.], 42 * ms), (13, 1, [510., 300.], 42 * ms)]));
        assert_eq!(flagged_idx1.len(), 1);
        assert_eq!((flagged_idx1[0].id, flagged_idx1[0].phase, flagged_idx1[0].cancel_reason), (p2[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));
        let survivor_up = feed(&mut router, finger_touch_inputs(ACTION_UP, FLAG_CANCELED, &[(12, 1, [320., 300.], 46 * ms)]));
        assert_eq!(survivor_up.len(), 1);
        assert_eq!((survivor_up[0].id, survivor_up[0].phase, survivor_up[0].cancel_reason), (p1[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let d3 = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(9, 1, [400., 300.], 50 * ms)]));
        let cancel_all = feed(&mut router, finger_touch_inputs(ACTION_CANCEL, 0, &[(9, 1, [420., 300.], 60 * ms)]));
        assert_eq!(cancel_all.len(), 1);
        assert_eq!((cancel_all[0].id, cancel_all[0].phase, cancel_all[0].cancel_reason), (d3[0].id, ctk::PointerPhase::Cancel, TouchCancelReason::Rollback));

        let d4 = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(10, 1, [400., 300.], 70 * ms)]));
        let up = feed(&mut router, finger_touch_inputs(ACTION_UP, 0, &[(10, 1, [440., 300.], 80 * ms)]));
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].id, up[0].phase), (d4[0].id, ctk::PointerPhase::Up));

        let d5 = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(11, 1, [400., 300.], 90 * ms)]));
        let replaced = feed(&mut router, finger_touch_inputs(ACTION_DOWN, 0, &[(11, 1, [450., 300.], 100 * ms)]));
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
            .with_content_dismissal(Some(ctk_scene::PresentedContentDismissal {
                generation: 1,
                outlines: Arc::from([ctk_scene::PopupOutline::rectangular(sheet)]),
                consume_mouse: true,
                consume_touch: true,
                consume_pen: false,
                pending_touch_chord: true,
                touch_slop: 8.0,
            }));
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
                .map(|(slot, phase, s)| TouchInput {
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

        let down_touch = RouterInput::touch_frame(1.0, finger_touch_inputs(ACTION_DOWN, 0, &[(0, 1, [556.0, 1017.0], 100)])).unwrap();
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
}
