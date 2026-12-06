use ctk::KeyModifiers;

const ACTION_MASK: i32 = 0xff;
const ACTION_POINTER_INDEX_SHIFT: i32 = 8;
const ACTION_DOWN: i32 = 0;
const ACTION_UP: i32 = 1;
const ACTION_MOVE: i32 = 2;
const ACTION_CANCEL: i32 = 3;
const ACTION_POINTER_DOWN: i32 = 5;
const ACTION_POINTER_UP: i32 = 6;
const ACTION_HOVER_MOVE: i32 = 7;
const ACTION_HOVER_ENTER: i32 = 9;
const ACTION_HOVER_EXIT: i32 = 10;
const FLAG_CANCELED: i32 = 0x20;
const TOOL_TYPE_STYLUS: i32 = 2;
const TOOL_TYPE_MOUSE: i32 = 3;
const TOOL_TYPE_ERASER: i32 = 4;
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

pub(crate) fn finger_samples(
    action: i32,
    flags: i32,
    pointers: impl IntoIterator<Item = (i32, i32)>,
    samples: impl Fn(usize, Contact) -> Vec<Sample>,
) -> Vec<(i32, ctk::PointerPhase, Sample)> {
    let mut fingers = Vec::new();
    for (pointer, (id, tool_type)) in pointers.into_iter().enumerate() {
        if tool(tool_type) != Tool::Finger { continue; }
        let Some(contact) = contact(action, flags, pointer) else { continue };
        let phase = match contact {
            Contact::Down => ctk::PointerPhase::Down,
            Contact::Move => ctk::PointerPhase::Move,
            Contact::Up => ctk::PointerPhase::Up,
            Contact::Cancel => ctk::PointerPhase::Cancel,
            Contact::Hover | Contact::Leave => continue,
        };
        fingers.extend(samples(pointer, contact).into_iter().map(|sample| (id, phase, sample)));
    }
    fingers
}

pub(crate) fn tool(tool_type: i32) -> Tool {
    match tool_type {
        TOOL_TYPE_STYLUS => Tool::Pen,
        TOOL_TYPE_ERASER => Tool::Eraser,
        TOOL_TYPE_MOUSE => Tool::Mouse,
        _ => Tool::Finger,
    }
}

pub(crate) fn modifiers(meta_state: i32) -> KeyModifiers {
    KeyModifiers {
        ctrl: meta_state & META_CTRL_ON != 0,
        shift: meta_state & META_SHIFT_ON != 0,
        alt: meta_state & META_ALT_ON != 0,
        logo: meta_state & META_META_ON != 0,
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
}
