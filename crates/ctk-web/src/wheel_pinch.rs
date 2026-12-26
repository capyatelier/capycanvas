use crate::browser::WheelPinchDecoder;
use ctk_runtime::router::RouterInput;
use ctk_runtime::state::GesturePhase;

pub(crate) const WHEEL_PINCH_QUIET_NS: u64 = 120_000_000;
pub(crate) const DOM_DELTA_PIXEL: u32 = 0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RealCtrl {
    #[default]
    Unknown,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RealCtrlTracker {
    known: bool,
    left: bool,
    right: bool,
    generic: bool,
}

impl RealCtrlTracker {
    fn state(self) -> RealCtrl {
        if !self.known { RealCtrl::Unknown } else if self.left || self.right || self.generic { RealCtrl::Down } else { RealCtrl::Up }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn on_key(&mut self, key: &str, code: &str, pressed: bool, ctrl_key: bool) {
        self.known = true;
        match code {
            "ControlLeft" => {
                self.left = pressed;
                if !pressed && !ctrl_key { self.generic = false; }
            }
            "ControlRight" => {
                self.right = pressed;
                if !pressed && !ctrl_key { self.generic = false; }
            }
            _ if key == "Control" => {
                self.generic = pressed;
                if !pressed && !ctrl_key { self.left = false; self.right = false; }
            }
            _ => self.sync_modifier(ctrl_key),
        }
    }

    fn sync_modifier(&mut self, ctrl_key: bool) {
        self.known = true;
        if ctrl_key {
            if !self.left && !self.right { self.generic = true; }
        } else {
            self.left = false;
            self.right = false;
            self.generic = false;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RawWheelPinchEvent {
    pub(crate) position_logical: [f32; 2],
    pub(crate) delta_x: f64,
    pub(crate) delta_y: f64,
    pub(crate) delta_mode: u32,
    pub(crate) ctrl_key: bool,
    pub(crate) shift_key: bool,
    pub(crate) alt_key: bool,
    pub(crate) meta_key: bool,
    pub(crate) buttons: u16,
    pub(crate) momentum: Option<bool>,
    pub(crate) scale_factor: f32,
    pub(crate) receipt_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PinchStep {
    pub(crate) phase: GesturePhase,
    pub(crate) origin_logical: Option<[f32; 2]>,
    pub(crate) scale_factor: f32,
    pub(crate) gesture_scale: f32,
    pub(crate) time_ns: u64,
}

impl PinchStep {
    pub(crate) fn into_router_input(self) -> RouterInput {
        RouterInput::Pinch {
            phase: self.phase,
            origin_logical: self.origin_logical,
            delta_logical: [0.0, 0.0],
            scale_factor: self.scale_factor,
            gesture_scale: Some(self.gesture_scale),
            rotation_radians: 0.0,
            time_ns: self.time_ns,
            explicit_end: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PinchSteps {
    steps: [Option<PinchStep>; 3],
    len: usize,
}

impl PinchSteps {
    fn push(&mut self, step: PinchStep) {
        self.steps[self.len] = Some(step);
        self.len += 1;
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = PinchStep> + '_ {
        self.steps[..self.len].iter().flatten().copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WheelDecision {
    Pinch(PinchSteps),
    Scroll { ended_pinch: Option<PinchStep> },
    Suppress { ended_pinch: Option<PinchStep> },
}

#[derive(Clone, Copy, Debug)]
struct ActiveWheelPinch {
    anchor: [f32; 2],
    scale: f64,
    scale_factor: f32,
    last_time_ns: u64,
    deadline_ns: u64,
}

pub(crate) struct WebWheelPinch {
    decoder: WheelPinchDecoder,
    physical_ctrl: RealCtrlTracker,
    safari_gesture_active: bool,
    active: Option<ActiveWheelPinch>,
}

impl WebWheelPinch {
    pub(crate) fn new(decoder: WheelPinchDecoder) -> Self {
        Self { decoder, physical_ctrl: RealCtrlTracker::default(), safari_gesture_active: false, active: None }
    }

    #[cfg(test)]
    pub(crate) fn real_ctrl(&self) -> RealCtrl {
        self.physical_ctrl.state()
    }

    pub(crate) fn next_deadline_ns(&self) -> Option<u64> {
        self.active.map(|active| active.deadline_ns)
    }

    pub(crate) fn tick(&mut self, now_ns: u64) -> Option<PinchStep> {
        self.active.filter(|active| now_ns >= active.deadline_ns).and_then(|_| self.finish_active())
    }

    pub(crate) fn on_focus_lost(&mut self) -> Option<PinchStep> {
        self.physical_ctrl.clear();
        self.safari_gesture_active = false;
        self.finish_active()
    }

    pub(crate) fn on_key(&mut self, key: &str, code: &str, pressed: bool, ctrl_key: bool) -> Option<PinchStep> {
        self.physical_ctrl.on_key(key, code, pressed, ctrl_key);
        (pressed || self.physical_ctrl.state() != RealCtrl::Up).then(|| self.finish_active()).flatten()
    }

    pub(crate) fn on_pointer(&mut self, ctrl_key: bool, interrupts_pinch: bool) -> Option<PinchStep> {
        self.physical_ctrl.sync_modifier(ctrl_key);
        (interrupts_pinch || self.physical_ctrl.state() != RealCtrl::Up).then(|| self.finish_active()).flatten()
    }

    pub(crate) fn on_safari_gesture(&mut self, phase: GesturePhase) -> Option<PinchStep> {
        match phase {
            GesturePhase::Begin => {
                self.safari_gesture_active = true;
                self.finish_active()
            }
            GesturePhase::Update => None,
            GesturePhase::End | GesturePhase::Cancel => {
                self.safari_gesture_active = false;
                None
            }
        }
    }

    pub(crate) fn on_wheel(&mut self, event: RawWheelPinchEvent, has_active_touches: bool) -> WheelDecision {
        let expired = self.tick(event.receipt_ns);
        if !event.delta_x.is_finite() || !event.delta_y.is_finite()
            || ((self.safari_gesture_active || has_active_touches) && event.ctrl_key && self.physical_ctrl.state() != RealCtrl::Down)
        {
            return WheelDecision::Suppress { ended_pinch: expired.or_else(|| self.finish_active()) };
        }
        let eligible = self.physical_ctrl.state() == RealCtrl::Up && event.ctrl_key && !event.shift_key && !event.alt_key
            && !event.meta_key && event.buttons == 0 && event.delta_mode == DOM_DELTA_PIXEL
            && event.momentum != Some(true) && event.delta_x == 0.0;
        if !eligible {
            return WheelDecision::Scroll { ended_pinch: expired.or_else(|| self.finish_active()) };
        }
        if event.delta_y == 0.0 {
            return WheelDecision::Suppress { ended_pinch: expired };
        }
        let current = self.active.map_or(1.0, |active| active.scale);
        let Some(next_scale) = decode_scale(self.decoder, current, event.delta_y) else {
            return WheelDecision::Suppress { ended_pinch: expired };
        };
        let deadline_ns = event.receipt_ns.saturating_add(WHEEL_PINCH_QUIET_NS);
        let mut steps = PinchSteps::default();
        if let Some(ended) = expired { steps.push(ended); }
        let anchor = match &mut self.active {
            Some(active) => {
                active.scale = next_scale;
                active.scale_factor = event.scale_factor;
                active.last_time_ns = event.receipt_ns;
                active.deadline_ns = deadline_ns;
                active.anchor
            }
            None => {
                self.active = Some(ActiveWheelPinch {
                    anchor: event.position_logical,
                    scale: next_scale,
                    scale_factor: event.scale_factor,
                    last_time_ns: event.receipt_ns,
                    deadline_ns,
                });
                steps.push(PinchStep {
                    phase: GesturePhase::Begin,
                    origin_logical: Some(event.position_logical),
                    scale_factor: event.scale_factor,
                    gesture_scale: 1.0,
                    time_ns: event.receipt_ns,
                });
                event.position_logical
            }
        };
        steps.push(PinchStep {
            phase: GesturePhase::Update,
            origin_logical: Some(anchor),
            scale_factor: event.scale_factor,
            gesture_scale: next_scale as f32,
            time_ns: event.receipt_ns,
        });
        WheelDecision::Pinch(steps)
    }

    fn finish_active(&mut self) -> Option<PinchStep> {
        let active = self.active.take()?;
        Some(PinchStep {
            phase: GesturePhase::End,
            origin_logical: Some(active.anchor),
            scale_factor: active.scale_factor,
            gesture_scale: active.scale as f32,
            time_ns: active.last_time_ns,
        })
    }
}

fn decode_scale(decoder: WheelPinchDecoder, current: f64, delta_y: f64) -> Option<f64> {
    let next = match decoder {
        WheelPinchDecoder::Exp => current * (-delta_y / 100.0).exp(),
        WheelPinchDecoder::Additive => current - delta_y / 100.0,
    };
    let as_f32 = next as f32;
    (next.is_finite() && next > 0.0 && as_f32.is_finite() && as_f32 > 0.0).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    const LN_2_HUNDRED: f64 = 69.314_718_055_994_53;

    fn wheel(delta_y: f64, receipt_ms: u64) -> RawWheelPinchEvent {
        RawWheelPinchEvent {
            position_logical: [400.0, 300.0],
            delta_x: 0.0,
            delta_y,
            delta_mode: DOM_DELTA_PIXEL,
            ctrl_key: true,
            shift_key: false,
            alt_key: false,
            meta_key: false,
            buttons: 0,
            momentum: None,
            scale_factor: 1.0,
            receipt_ns: receipt_ms * MS,
        }
    }

    fn pinch_steps(decision: WheelDecision) -> Vec<PinchStep> {
        match decision {
            WheelDecision::Pinch(steps) => steps.iter().collect(),
            other => panic!("expected pinch, got {other:?}"),
        }
    }

    #[test]
    fn exp_decoder_reaches_double_in_one_packet_or_uneven_pieces_and_returns_to_one() {
        for scale_factor in [1.0_f32, 1.5, 2.0] {
            let mut single = WebWheelPinch::new(WheelPinchDecoder::Exp);
            single.on_pointer(false, false);
            let mut first = wheel(-LN_2_HUNDRED, 10);
            first.scale_factor = scale_factor;
            let steps = pinch_steps(single.on_wheel(first, false));
            assert_eq!(steps.len(), 2);
            assert_eq!(steps[0].phase, GesturePhase::Begin);
            assert_eq!(steps[0].gesture_scale, 1.0);
            assert_eq!(steps[0].scale_factor, scale_factor);
            assert_eq!(steps[1].phase, GesturePhase::Update);
            assert!((steps[1].gesture_scale - 2.0).abs() < 1e-6);

            let mut back = wheel(LN_2_HUNDRED, 20);
            back.scale_factor = scale_factor;
            let back_steps = pinch_steps(single.on_wheel(back, false));
            assert_eq!(back_steps.len(), 1);
            assert!((back_steps[0].gesture_scale - 1.0).abs() < 1e-6);

            let mut pieces = WebWheelPinch::new(WheelPinchDecoder::Exp);
            pieces.on_pointer(false, false);
            let mut last = 1.0;
            for (index, dy) in [-11.5, -27.814_718_055_994_53, -30.0].into_iter().enumerate() {
                let mut event = wheel(dy, 10 + index as u64 * 16);
                event.scale_factor = scale_factor;
                event.position_logical = [400.0 + index as f32 * 5.0, 300.0];
                let out = pinch_steps(pieces.on_wheel(event, false));
                assert_eq!(out.last().unwrap().origin_logical, Some([400.0, 300.0]));
                last = out.last().unwrap().gesture_scale;
            }
            assert!((last - 2.0).abs() < 1e-6);

            for (index, dy) in [19.314_718_055_994_53, 50.0].into_iter().enumerate() {
                let mut event = wheel(dy, 70 + index as u64 * 16);
                event.scale_factor = scale_factor;
                let out = pinch_steps(pieces.on_wheel(event, false));
                last = out.last().unwrap().gesture_scale;
            }
            assert!((last - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn additive_decoder_handles_firefox_windows_and_linux_steps_and_halving() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Additive);
        pinch.on_pointer(false, false);
        let first = pinch_steps(pinch.on_wheel(wheel(-50.0, 10), false));
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].phase, GesturePhase::Begin);
        assert!((first[1].gesture_scale - 1.5).abs() < 1e-6);

        let second = pinch_steps(pinch.on_wheel(wheel(-50.0, 26), false));
        assert_eq!(second.len(), 1);
        assert!((second[0].gesture_scale - 2.0).abs() < 1e-6);

        let back = pinch_steps(pinch.on_wheel(wheel(100.0, 42), false));
        assert!((back[0].gesture_scale - 1.0).abs() < 1e-6);

        assert_eq!(pinch.tick(161 * MS), None);
        let ended = pinch.tick(162 * MS).expect("quiet expiry ends gesture");
        assert_eq!(ended.phase, GesturePhase::End);
        assert!((ended.gesture_scale - 1.0).abs() < 1e-6);
        assert_eq!(pinch.next_deadline_ns(), None);

        let half = pinch_steps(pinch.on_wheel(wheel(50.0, 200), false));
        assert_eq!(half.len(), 2);
        assert!((half[1].gesture_scale - 0.5).abs() < 1e-6);

        let mut single = WebWheelPinch::new(WheelPinchDecoder::Additive);
        single.on_pointer(false, false);
        let doubled = pinch_steps(single.on_wheel(wheel(-100.0, 10), false));
        assert!((doubled[1].gesture_scale - 2.0).abs() < 1e-6);

        let mut gtk = WebWheelPinch::new(WheelPinchDecoder::Additive);
        gtk.on_pointer(false, false);
        let start = pinch_steps(gtk.on_wheel(wheel(-0.1, 10), false));
        assert!((start[1].gesture_scale - 1.001).abs() < 1e-6);
        let next = pinch_steps(gtk.on_wheel(wheel(-100.0, 26), false));
        assert!((next[0].gesture_scale - 2.001).abs() < 1e-6);

        let mut invalid = WebWheelPinch::new(WheelPinchDecoder::Additive);
        invalid.on_pointer(false, false);
        assert_eq!(invalid.on_wheel(wheel(150.0, 10), false), WheelDecision::Suppress { ended_pinch: None });
        assert_eq!(invalid.next_deadline_ns(), None);
    }

    #[test]
    fn real_ctrl_left_right_unknown_blur_and_pre_focus_keep_ctrl_wheel_as_scroll() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Exp);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Unknown);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 10), false), WheelDecision::Scroll { ended_pinch: None });

        pinch.on_pointer(false, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Up);

        pinch.on_key("Control", "ControlLeft", true, true);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Down);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 20), false), WheelDecision::Scroll { ended_pinch: None });

        pinch.on_key("Control", "ControlRight", true, true);
        pinch.on_key("Control", "ControlLeft", false, true);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Down);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 30), false), WheelDecision::Scroll { ended_pinch: None });

        pinch.on_key("Control", "ControlRight", false, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Up);
        assert!(matches!(pinch.on_wheel(wheel(-50.0, 40), false), WheelDecision::Pinch(_)));

        let ended = pinch.on_focus_lost();
        assert_eq!(ended.map(|step| step.phase), Some(GesturePhase::End));
        assert_eq!(pinch.real_ctrl(), RealCtrl::Unknown);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 50), false), WheelDecision::Scroll { ended_pinch: None });

        pinch.on_pointer(true, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Down);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 60), false), WheelDecision::Scroll { ended_pinch: None });

        pinch.on_key("Control", "ControlLeft", false, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Up);
        assert!(matches!(pinch.on_wheel(wheel(-50.0, 70), false), WheelDecision::Pinch(_)));
    }

    #[test]
    fn non_pixel_sideways_extra_modifiers_momentum_and_buttons_stay_scroll() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Exp);
        pinch.on_pointer(false, false);
        let mut cases = Vec::new();

        let mut line = wheel(-3.0, 10);
        line.delta_mode = 1;
        cases.push(line);

        let mut page = wheel(-1.0, 20);
        page.delta_mode = 2;
        cases.push(page);

        let mut sideways = wheel(-20.0, 30);
        sideways.delta_x = 1.0;
        cases.push(sideways);

        let mut shifted = wheel(-20.0, 40);
        shifted.shift_key = true;
        cases.push(shifted);

        let mut alt = wheel(-20.0, 50);
        alt.alt_key = true;
        cases.push(alt);

        let mut meta = wheel(-20.0, 60);
        meta.meta_key = true;
        cases.push(meta);

        let mut dragged = wheel(-20.0, 70);
        dragged.buttons = 1;
        cases.push(dragged);

        let mut momentum = wheel(-20.0, 80);
        momentum.momentum = Some(true);
        cases.push(momentum);

        let mut plain = wheel(-20.0, 90);
        plain.ctrl_key = false;
        cases.push(plain);

        for event in cases {
            assert_eq!(pinch.on_wheel(event, false), WheelDecision::Scroll { ended_pinch: None });
        }
    }

    #[test]
    fn safari_gesture_and_active_touches_suppress_duplicate_wheel_without_scrolling() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Exp);
        assert_eq!(pinch.on_safari_gesture(GesturePhase::Begin), None);
        assert_eq!(pinch.on_wheel(wheel(-40.0, 10), false), WheelDecision::Suppress { ended_pinch: None });

        pinch.on_pointer(false, false);
        assert_eq!(pinch.on_wheel(wheel(-40.0, 20), false), WheelDecision::Suppress { ended_pinch: None });
        assert_eq!(pinch.on_safari_gesture(GesturePhase::End), None);

        assert_eq!(pinch.on_wheel(wheel(-40.0, 30), true), WheelDecision::Suppress { ended_pinch: None });
        assert!(matches!(pinch.on_wheel(wheel(-40.0, 40), false), WheelDecision::Pinch(_)));

        let ended = pinch.on_safari_gesture(GesturePhase::Begin);
        assert_eq!(ended.map(|step| step.phase), Some(GesturePhase::End));
    }

    #[test]
    fn overdue_burst_ends_before_new_burst_and_zero_packet_does_not_extend_deadline() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Additive);
        pinch.on_pointer(false, false);
        let first = pinch_steps(pinch.on_wheel(wheel(-50.0, 10), false));
        assert_eq!(first.len(), 2);
        assert_eq!(pinch.next_deadline_ns(), Some(130 * MS));

        assert_eq!(pinch.on_wheel(wheel(0.0, 50), false), WheelDecision::Suppress { ended_pinch: None });
        assert_eq!(pinch.next_deadline_ns(), Some(130 * MS));

        let restarted = pinch_steps(pinch.on_wheel(wheel(-50.0, 140), false));
        assert_eq!(restarted.len(), 3);
        assert_eq!(restarted[0].phase, GesturePhase::End);
        assert!((restarted[0].gesture_scale - 1.5).abs() < 1e-6);
        assert_eq!(restarted[1].phase, GesturePhase::Begin);
        assert_eq!(restarted[2].phase, GesturePhase::Update);
        assert!((restarted[2].gesture_scale - 1.5).abs() < 1e-6);
    }

    #[test]
    fn altgr_generic_control_repeats_and_interrupting_inputs_are_handled_cleanly() {
        let mut pinch = WebWheelPinch::new(WheelPinchDecoder::Exp);
        pinch.on_pointer(false, false);

        pinch.on_key("Control", "", true, true);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Down);
        assert_eq!(pinch.on_wheel(wheel(-50.0, 10), false), WheelDecision::Scroll { ended_pinch: None });
        pinch.on_key("Control", "", false, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Up);

        pinch.on_key("Control", "ControlLeft", true, true);
        pinch.on_key("AltGraph", "AltRight", true, true);
        let mut altgr = wheel(-50.0, 20);
        altgr.alt_key = true;
        assert_eq!(pinch.on_wheel(altgr, false), WheelDecision::Scroll { ended_pinch: None });
        pinch.on_key("AltGraph", "AltRight", false, false);
        assert_eq!(pinch.real_ctrl(), RealCtrl::Up);

        assert!(matches!(pinch.on_wheel(wheel(-50.0, 30), false), WheelDecision::Pinch(_)));
        assert_eq!(pinch.on_pointer(false, false), None);
        let ended = pinch.on_pointer(false, true);
        assert_eq!(ended.map(|step| step.phase), Some(GesturePhase::End));
        assert_eq!(pinch.next_deadline_ns(), None);

        assert!(matches!(pinch.on_wheel(wheel(-50.0, 40), false), WheelDecision::Pinch(_)));
        let ended_on_key = pinch.on_key("Process", "KeyA", true, false);
        assert_eq!(ended_on_key.map(|step| step.phase), Some(GesturePhase::End));

        assert!(matches!(pinch.on_wheel(wheel(-50.0, 50), false), WheelDecision::Pinch(_)));
        let mut plain_scroll = wheel(12.0, 60);
        plain_scroll.ctrl_key = false;
        assert!(matches!(
            pinch.on_wheel(plain_scroll, false),
            WheelDecision::Scroll { ended_pinch: Some(step) } if step.phase == GesturePhase::End
        ));
    }
}
