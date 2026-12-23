use ctk::{KeyModifiers, MouseButton};
use ctk_runtime::router::ScrollMotion;
use ctk_runtime::state::{PinnedPresentation, RuntimeCore};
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
const TOOL_TYPE_STYLUS: i32 = 2;
const TOOL_TYPE_MOUSE: i32 = 3;
const TOOL_TYPE_ERASER: i32 = 4;
const TOOL_TYPE_PALM: i32 = 5;
const MOUSE_BUTTONS: [(i32, MouseButton); 5] = [
    (0x01, MouseButton::Primary), (0x02, MouseButton::Secondary), (0x04, MouseButton::Middle), (0x08, MouseButton::Other), (0x10, MouseButton::Other),
];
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

pub(crate) fn mouse_buttons(contact: Contact, button_state: i32) -> i32 {
    match contact {
        Contact::Down if button_state & 0x1f == 0 => 0x01,
        Contact::Cancel | Contact::Leave => 0,
        _ => button_state & 0x1f,
    }
}

pub(crate) fn button_changes(previous: i32, current: i32) -> Vec<(MouseButton, bool)> {
    MOUSE_BUTTONS.iter().filter(|(bit, _)| (previous ^ current) & bit != 0).map(|&(bit, button)| (button, current & bit != 0)).collect()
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

pub(crate) fn has_finger_down(action: i32, tool_types: impl IntoIterator<Item = i32>) -> bool {
    matches!(action & ACTION_MASK, ACTION_DOWN | ACTION_POINTER_DOWN)
        && tool_types.into_iter().nth(((action >> ACTION_POINTER_INDEX_SHIFT) & ACTION_MASK) as usize).is_some_and(|t| tool(t) == Tool::Finger)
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

    pub(crate) struct MotionEvent {
        raw: NonNull<ndk_sys::AInputEvent>,
        pub(crate) receipt_ns: u64,
        pub(crate) predicted: bool,
        pub(crate) prediction_available: bool,
    }

    unsafe impl Send for MotionEvent {}

    impl Drop for MotionEvent {
        fn drop(&mut self) {
            unsafe { ndk_sys::AInputEvent_release(self.raw.as_ptr()) };
        }
    }

    impl MotionEvent {
        pub(crate) fn from_java(env: &jni::JNIEnv, event: &jni::objects::JObject, receipt_ns: u64, predicted: bool, prediction_available: bool) -> Option<Self> {
            let raw = unsafe { ndk_sys::AMotionEvent_fromJava(env.get_native_interface().cast(), event.as_raw().cast()) };
            NonNull::new(raw.cast_mut()).map(|raw| Self { raw, receipt_ns, predicted, prediction_available })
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

        pub(crate) fn has_finger_down(&self) -> bool {
            super::has_finger_down(self.action(), (0..self.pointer_count()).map(|pointer| self.tool_type(pointer)))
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
        assert_eq!(button_changes(0x01, 0x03), [(MouseButton::Secondary, true)]);
        assert_eq!(button_changes(0x05, 0x00), [(MouseButton::Primary, false), (MouseButton::Middle, false)]);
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
        assert!(has_finger_down(down_action, [1]));
        assert!(!has_finger_down(down_action, [TOOL_TYPE_STYLUS]));
        assert!(!has_finger_down(ACTION_MOVE, [1]));
        assert!(queue.push_motion(has_finger_down(down_action, [1]), |pin| (down_action, [48.0, 434.0], 10 * ms, pin)));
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
            if let Some(frame) = RouterInput::touch_frame_with(1.0, contacts, pin) {
                router.handle(frame, |act| {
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
        assert!(queue.push_motion(has_finger_down(ACTION_DOWN, [1]), |pin| (ACTION_DOWN, [48.0, 434.0], 40 * ms, pin)));
        shared.ui.publish_presented_hits(4, ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        assert_eq!(shared.ui.presentation().1, 3);
        drop(queue.disconnect());
        assert_eq!(shared.ui.presentation().1, 4, "disconnecting with a queued motion must drop its PinnedPresentation and unpin");
    }
}
