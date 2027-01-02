use content_input::{
    Axes, BatchMeta, ContactNormalizer, ContentBatch, DeviceFeatures, DeviceIdentity, Estimate, InputDevice, PenPhase, PressButton,
    Sample, SampleFlags, ToolKind,
};
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Arc;

pub(crate) const FORCE: u8 = 1 << 0;
pub(crate) const AZIMUTH: u8 = 1 << 1;
pub(crate) const ALTITUDE: u8 = 1 << 2;
pub(crate) const LOCATION: u8 = 1 << 3;
pub(crate) const ROLL: u8 = 1 << 4;

const PENCIL_DEVICE: u64 = 1;
const PENDING_CAPACITY: usize = 4096;

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn pressure(force: f64, maximum: f64) -> f32 {
    if maximum > 0. { (force / maximum) as f32 } else { 1. }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn uikit_roll(roll_angle: f64) -> f64 {
    if roll_angle == 0.0 { 0.0 } else { (-roll_angle).rem_euclid(std::f64::consts::TAU) }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn tablet_touch(location: [f64; 2], pressure: f32, tilt: [f64; 2], rotation_degrees: f64, time_ns: u64) -> PencilTouch {
    let lean = 1.55;
    let [x, y] = [tilt[0], -tilt[1]].map(|fraction| (fraction * std::f64::consts::FRAC_PI_2).clamp(-lean, lean).tan());
    PencilTouch {
        location,
        pressure,
        altitude: 1f64.atan2(x.hypot(y)),
        azimuth: y.atan2(x),
        roll: rotation_degrees.to_radians(),
        roll_unverified: true,
        time_ns,
        ..PencilTouch::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PencilTouch {
    pub(crate) location: [f64; 2],
    pub(crate) pressure: f32,
    pub(crate) altitude: f64,
    pub(crate) azimuth: f64,
    pub(crate) roll: f64,
    pub(crate) roll_unverified: bool,
    pub(crate) distance: f32,
    pub(crate) time_ns: u64,
    pub(crate) update: Option<u64>,
    pub(crate) estimated: u8,
    pub(crate) expecting: u8,
}

impl PencilTouch {
    fn rolls(&self) -> bool {
        (self.estimated | self.expecting) & ROLL != 0
    }

    fn has_roll(&self) -> bool {
        self.rolls() || (!self.roll_unverified && self.roll.is_finite() && self.roll != 0.0)
    }

    fn sample(&self, scale: f64, phase: PenPhase) -> Sample {
        let (lean, upright) = (self.altitude.cos(), self.altitude.sin());
        Sample {
            position: self.location.map(|value| (value * scale) as f32),
            pressure: self.pressure,
            tilt: [(lean * self.azimuth.cos()).atan2(upright) as f32, (lean * self.azimuth.sin()).atan2(upright) as f32],
            twist: self.roll as f32,
            distance: self.distance,
            time_ns: self.time_ns,
            phase,
            estimate: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    contact: u64,
    token: NonZeroU64,
    scale: f64,
    flags: SampleFlags,
    sample: Sample,
    expecting: u8,
}

impl Pending {
    fn estimate(&self) -> Estimate {
        Estimate { token: self.token, more_expected: self.expecting != 0 }
    }

    fn merge(&mut self, update: &PencilTouch) {
        let observed = update.sample(self.scale, self.sample.phase);
        if self.expecting & FORCE != 0 {
            self.sample.pressure = observed.pressure;
        }
        if self.expecting & (AZIMUTH | ALTITUDE) != 0 {
            self.sample.tilt = observed.tilt;
        }
        if self.expecting & LOCATION != 0 {
            self.sample.position = observed.position;
        }
        if self.expecting & ROLL != 0 {
            self.sample.twist = observed.twist;
        }
        self.expecting &= update.expecting;
    }
}

#[derive(Default)]
struct Estimates {
    pending: HashMap<u64, Pending>,
    issued: u64,
}

impl Estimates {
    fn capture(&mut self, touch: &PencilTouch, contact: &Contact, scale: f64, sample: Sample) -> (Option<Estimate>, Option<Pending>) {
        let Some(key) = touch.update else { return (None, None) };
        if self.pending.get(&key).is_some_and(|pending| pending.contact == contact.serial)
            && let Some(update) = self.correct(key, touch)
        {
            return ((update.expecting != 0).then(|| update.estimate()), Some(update));
        }
        if touch.expecting == 0 {
            return (None, None);
        }
        let mut released = self.pending.remove(&key);
        if self.pending.len() >= PENDING_CAPACITY
            && let Some(oldest) = self.pending.iter().min_by_key(|(_, pending)| pending.token).map(|(key, _)| *key)
        {
            released = self.pending.remove(&oldest);
        }
        let token = NonZeroU64::MIN.saturating_add(self.issued);
        self.issued += 1;
        let pending = Pending { contact: contact.serial, token, scale, flags: contact.flags, sample, expecting: touch.expecting };
        self.pending.insert(key, pending);
        (Some(pending.estimate()), released.map(|released| Pending { expecting: 0, ..released }))
    }

    fn correct(&mut self, key: u64, update: &PencilTouch) -> Option<Pending> {
        let pending = self.pending.get_mut(&key)?;
        pending.merge(update);
        let corrected = *pending;
        if corrected.expecting == 0 {
            self.pending.remove(&key);
        }
        Some(corrected)
    }
}

struct Contact {
    serial: u64,
    flags: SampleFlags,
    last_ns: Option<u64>,
}

pub(crate) struct PencilInput {
    device: Arc<InputDevice>,
    tool: ToolKind,
    side_button: PressButton,
    contacts: HashMap<usize, Contact>,
    serials: u64,
    hover_roll: bool,
    estimates: Estimates,
    normalizer: ContactNormalizer,
}

impl Default for PencilInput {
    fn default() -> Self {
        let device = InputDevice::pen(
            PENCIL_DEVICE,
            Axes(Axes::PRESSURE.0 | Axes::TILT.0 | Axes::TWIST.0 | Axes::DISTANCE.0),
            DeviceFeatures(DeviceFeatures::HISTORY.0 | DeviceFeatures::PREDICTION.0 | DeviceFeatures::ESTIMATES.0 | DeviceFeatures::HOVER.0),
            0,
        );
        Self {
            device: Arc::new(device),
            tool: ToolKind::Pen,
            side_button: PressButton::Primary,
            contacts: HashMap::new(),
            serials: 0,
            hover_roll: false,
            estimates: Estimates::default(),
            normalizer: ContactNormalizer::new(),
        }
    }
}

impl PencilInput {
    pub(crate) fn contact(&self) -> u64 {
        self.device.id
    }

    pub(crate) fn drawing(&self) -> bool {
        !self.contacts.is_empty()
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn identify(&mut self, identity: DeviceIdentity) {
        if self.device.identity != identity {
            self.device = Arc::new(InputDevice { identity, ..InputDevice::clone(&self.device) });
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn set_tool(&mut self, tool: ToolKind) {
        self.tool = tool;
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn holds_side_button(&self) -> bool {
        self.side_button != PressButton::Primary
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn take_side_button(&mut self, button: ctk::MouseButton, pressed: bool, over_ui: bool) -> bool {
        let button = PressButton::pen_side(
            PressButton::Primary,
            button == ctk::MouseButton::Secondary,
            button == ctk::MouseButton::Middle,
            button == ctk::MouseButton::Other,
        );
        if button == PressButton::Primary {
            return false;
        }
        let taken = if pressed { self.drawing() || !over_ui } else { self.side_button == button };
        if taken { self.side_button = if pressed { button } else { PressButton::Primary }; }
        taken
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) fn align(&mut self, tilt_frame: [[f32; 2]; 2]) {
        if self.device.tilt_frame != tilt_frame {
            self.device = Arc::new(InputDevice { tilt_frame, ..InputDevice::clone(&self.device) });
        }
    }

    pub(crate) fn leave_hover(&mut self) {
        self.hover_roll = false;
        self.side_button = PressButton::Primary;
    }

    fn meta(&self, flags: SampleFlags, received_ns: u64) -> BatchMeta {
        BatchMeta::new(Arc::clone(&self.device), self.device.id, self.tool, flags, received_ns).with_button(self.side_button)
    }

    fn correction(&mut self, pending: &Pending, received_ns: u64) -> Option<ContentBatch> {
        let sample = Sample { estimate: Some(pending.estimate()), ..pending.sample };
        let meta = self.meta(pending.flags, received_ns);
        self.normalizer.normalize_correction_one(meta, sample)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn touches(&mut self, key: usize, phase: PenPhase, coalesced: &[PencilTouch], predicted: &[PencilTouch], scale: f64,
        received_ns: u64, mut emit: impl FnMut(ContentBatch)) {
        if coalesced.is_empty() {
            return;
        }
        if phase == PenPhase::Down {
            self.serials += 1;
            let has_roll = std::mem::take(&mut self.hover_roll) || coalesced.iter().any(PencilTouch::has_roll);
            let twist = if has_roll { SampleFlags::BARREL_TWIST.0 } else { 0 };
            self.contacts.insert(key, Contact { serial: self.serials, flags: SampleFlags(SampleFlags::MEASURED_TILT.0 | twist), last_ns: None });
        }
        let Some(mut contact) = self.contacts.remove(&key) else { return };
        let terminal = matches!(phase, PenPhase::Up | PenPhase::Cancel);
        let mut real = Vec::with_capacity(coalesced.len());
        for (index, touch) in coalesced.iter().enumerate() {
            let last = terminal && index + 1 == coalesced.len();
            if !last && contact.last_ns.is_some_and(|newest| touch.time_ns <= newest) {
                continue;
            }
            let sample_phase = if last { phase } else if contact.last_ns.is_none() { PenPhase::Down } else { PenPhase::Move };
            let mut sample = touch.sample(scale, sample_phase);
            sample.time_ns = sample.time_ns.max(contact.last_ns.unwrap_or(0));
            let (estimate, released) = self.estimates.capture(touch, &contact, scale, sample);
            if let Some(released) = released
                && let Some(batch) = self.correction(&released, received_ns)
            {
                emit(batch);
            }
            contact.last_ns = Some(sample.time_ns);
            real.push(Sample { estimate, ..sample });
        }
        let meta = self.meta(contact.flags, received_ns);
        self.normalizer.normalize_real_into(meta, &real, &mut emit);
        if terminal {
            if phase == PenPhase::Cancel {
                self.estimates.pending.retain(|_, pending| pending.contact != contact.serial);
            }
            return;
        }
        let ahead: Vec<_> = predicted.iter().map(|touch| touch.sample(scale, PenPhase::Move)).collect();
        let meta = self.meta(contact.flags, received_ns);
        self.normalizer.normalize_predicted_into(meta, &ahead, &mut emit);
        self.contacts.insert(key, contact);
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) fn update(&mut self, touch: &PencilTouch, received_ns: u64) -> Option<ContentBatch> {
        let corrected = self.estimates.correct(touch.update?, touch)?;
        self.correction(&corrected, received_ns)
    }

    pub(crate) fn hover(&mut self, touch: &PencilTouch, scale: f64, received_ns: u64) -> Option<ContentBatch> {
        if self.drawing() {
            return None;
        }
        self.hover_roll |= touch.has_roll();
        let sample = touch.sample(scale, PenPhase::Hover);
        let twist = if self.hover_roll { SampleFlags::BARREL_TWIST.0 } else { 0 };
        let meta = self.meta(SampleFlags(SampleFlags::MEASURED_TILT.0 | twist), received_ns);
        self.normalizer.normalize_real_one(meta, sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_4;

    #[test]
    fn mob_4_appkit_tablet_pressure_tilt_and_rotation_become_pen_samples_toward_the_barrel() {
        let mut tablet = PencilInput::default();
        let touch = tablet_touch([10., 20.], 0.6, [0.5, 0.25], 30., 5);
        let hover = tablet.hover(&touch, 2., 8).unwrap();
        assert!(!hover.flags().contains(SampleFlags::BARREL_TWIST));
        assert!((hover.first().twist - 30f32.to_radians()).abs() < 1e-6);
        let mut batches = Vec::new();
        tablet.set_tool(ToolKind::Eraser);
        tablet.touches(1, PenPhase::Down, &[touch], &[], 2., 9, |batch| batches.push(batch));
        let sample = batches[0].last();
        assert!(!batches[0].flags().contains(SampleFlags::BARREL_TWIST));
        assert_eq!((batches[0].tool(), sample.position, sample.pressure), (ToolKind::Eraser, [20., 40.], 0.6));
        let expected = [0.5 * std::f32::consts::FRAC_PI_2, -0.25 * std::f32::consts::FRAC_PI_2];
        assert!(sample.tilt.iter().zip(expected).all(|(tilt, expected)| (tilt - expected).abs() < 1e-5), "{:?}", sample.tilt);
        assert!((sample.twist - 30f32.to_radians()).abs() < 1e-6);
        let upright = tablet_touch([0., 0.], 1., [0., 0.], 0., 6).sample(1., PenPhase::Move);
        assert!(upright.tilt.iter().all(|tilt| tilt.abs() < 1e-6), "{:?}", upright.tilt);
        assert!(tablet_touch([0., 0.], 1., [1., -1.], 0., 7).sample(1., PenPhase::Move).tilt.iter().all(|tilt| tilt.is_finite()));
    }

    #[test]
    fn tablet_side_buttons_ride_on_pen_samples_over_the_canvas_and_stay_mouse_clicks_over_panels() {
        use ctk::MouseButton;

        let mut tablet = PencilInput::default();
        let hover = |tablet: &mut PencilInput, time_ns| tablet.hover(&touch(10., time_ns, None, 0), 2., time_ns).unwrap().button();
        assert_eq!(hover(&mut tablet, 1), PressButton::Primary);
        assert!(!tablet.take_side_button(MouseButton::Secondary, true, true), "a press over a panel stays a right click");
        assert!(!tablet.take_side_button(MouseButton::Secondary, false, false), "and so does its release, wherever the pen is by then");
        assert_eq!(hover(&mut tablet, 2), PressButton::Primary);
        assert!(tablet.take_side_button(MouseButton::Secondary, true, false));
        assert_eq!(hover(&mut tablet, 3), PressButton::Middle, "the lower side button");
        for (phase, time_ns) in [(PenPhase::Down, 4), (PenPhase::Move, 5), (PenPhase::Up, 6)] {
            let batches = send(&mut tablet, phase, &[touch(10. + time_ns as f64, time_ns, None, 0)], &[]);
            assert!(!batches.is_empty() && batches.iter().all(|batch| batch.button() == PressButton::Middle), "{phase:?}");
        }
        assert!(tablet.take_side_button(MouseButton::Secondary, false, true), "a held button is released over a panel too");
        assert_eq!(hover(&mut tablet, 7), PressButton::Primary);
        assert!(tablet.take_side_button(MouseButton::Middle, true, false));
        assert_eq!(hover(&mut tablet, 8), PressButton::Secondary, "the upper side button");
        assert!(tablet.take_side_button(MouseButton::Middle, false, false));
        assert_eq!(hover(&mut tablet, 9), PressButton::Primary);
        assert!(tablet.take_side_button(MouseButton::Other, true, false));
        assert_eq!(hover(&mut tablet, 10), PressButton::Other, "the third side button");
        assert!(!tablet.take_side_button(MouseButton::Middle, false, false), "releasing another button does not clear the third");
        assert!(tablet.take_side_button(MouseButton::Other, false, false));
        assert_eq!(hover(&mut tablet, 11), PressButton::Primary);
        assert!(tablet.take_side_button(MouseButton::Other, true, false));
        tablet.leave_hover();
        assert!(!tablet.holds_side_button(), "a pen out of range holds nothing");
    }

    fn touch(x: f64, time_ns: u64, update: Option<u64>, expecting: u8) -> PencilTouch {
        PencilTouch { location: [x, 20.], pressure: 0.25, altitude: FRAC_PI_4, time_ns, update, estimated: expecting, expecting, ..Default::default() }
    }

    fn send(pencil: &mut PencilInput, phase: PenPhase, coalesced: &[PencilTouch], predicted: &[PencilTouch]) -> Vec<ContentBatch> {
        let mut batches = Vec::new();
        pencil.touches(7, phase, coalesced, predicted, 2., 99, |batch| batches.push(batch));
        assert!(batches.iter().all(|batch| batch.validate().is_ok() && batch.device().id == pencil.contact()));
        batches
    }

    type Shape = (content_input::BatchKind, Vec<(PenPhase, Option<(u64, bool)>)>);

    fn shape(batches: &[ContentBatch]) -> Vec<Shape> {
        batches.iter().map(|batch| (batch.kind(), batch.samples().iter()
            .map(|sample| (sample.phase, sample.estimate.map(|estimate| (estimate.token.get(), estimate.more_expected)))).collect())).collect()
    }

    fn recorded_touch(field: &str) -> PencilTouch {
        let values: Vec<&str> = field.split(',').collect();
        let number = |index: usize| values[index].parse::<f64>().unwrap();
        PencilTouch {
            location: [number(0), number(1)],
            pressure: number(2) as f32,
            altitude: number(3),
            azimuth: number(4),
            roll: number(5),
            distance: number(6) as f32,
            time_ns: values[7].parse().unwrap(),
            update: values[8].parse().ok(),
            estimated: values[9].parse().unwrap(),
            expecting: values[10].parse().unwrap(),
            ..PencilTouch::default()
        }
    }

    fn replay(trace: &str) -> (PencilInput, Vec<ContentBatch>) {
        let mut pencil = PencilInput::default();
        let mut batches = Vec::new();
        for line in trace.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields[0] {
                "touches" => {
                    let phase = match fields[1] { "Down" => PenPhase::Down, "Move" => PenPhase::Move, "Up" => PenPhase::Up, _ => PenPhase::Cancel };
                    let (coalesced, predicted): (usize, usize) = (fields[4].parse().unwrap(), fields[5].parse().unwrap());
                    let touches: Vec<PencilTouch> = fields[6..].iter().map(|field| recorded_touch(field)).collect();
                    assert_eq!(touches.len(), coalesced + predicted, "{line}");
                    let (scale, received) = (fields[2].parse().unwrap(), fields[3].parse().unwrap());
                    pencil.touches(1, phase, &touches[..coalesced], &touches[coalesced..], scale, received, |batch| batches.push(batch));
                }
                "update" => batches.extend(pencil.update(&recorded_touch(fields[2]), fields[1].parse().unwrap())),
                "hover" => batches.extend(pencil.hover(&recorded_touch(fields[3]), fields[1].parse().unwrap(), fields[2].parse().unwrap())),
                other => panic!("unknown recorded callback {other}"),
            }
        }
        (pencil, batches)
    }

    #[test]
    fn recorded_pencil_sessions_replay_into_ordered_batches_whose_corrections_follow_their_samples() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pencil");
        let mut traces = 0;
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            let (pencil, batches) = replay(&std::fs::read_to_string(&path).unwrap());
            let name = path.display();
            let mut issued = std::collections::HashSet::new();
            let mut last_real_ns = 0;
            let real: Vec<&content_input::ValidatedSample> = batches.iter().filter(|batch| batch.kind() == content_input::BatchKind::Real).flat_map(|batch| batch.samples()).filter(|sample| sample.phase != PenPhase::Hover).collect();
            assert_eq!(real.first().map(|sample| sample.phase), Some(PenPhase::Down), "{name}: a contact starts with Down");
            assert!(matches!(real.last().map(|sample| sample.phase), Some(PenPhase::Up | PenPhase::Cancel)), "{name}: a contact ends with a lift");
            for batch in &batches {
                assert!(batch.validate().is_ok(), "{name}: {:?} batch is invalid", batch.kind());
                for sample in batch.samples() {
                    match batch.kind() {
                        content_input::BatchKind::Real if sample.phase != PenPhase::Hover => {
                            assert!(sample.time_ns >= last_real_ns, "{name}: real samples never go back in time");
                            last_real_ns = sample.time_ns;
                            issued.extend(sample.estimate.map(|estimate| estimate.token));
                        }
                        content_input::BatchKind::Predicted => assert!(sample.estimate.is_none() && sample.phase == PenPhase::Move, "{name}: predictions are plain moves"),
                        content_input::BatchKind::Correction => assert!(sample.estimate.is_some_and(|estimate| issued.contains(&estimate.token)), "{name}: a correction follows its sample"),
                        _ => {}
                    }
                }
            }
            assert!(!pencil.drawing(), "{name}: the replay ends with no open contact");
            traces += 1;
        }
        assert!(traces > 0, "no recorded Pencil traces in {}", directory.display());
    }

    #[test]
    fn uikit_pencil_touches_become_real_predicted_and_correction_batches_keyed_by_estimate_tokens() {
        use content_input::BatchKind::{Correction, Predicted, Real};
        use PenPhase::{Down, Move, Up};
        let mut pencil = PencilInput::default();
        let features = pencil.device.features;
        assert!(features.contains(DeviceFeatures::PREDICTION) && features.contains(DeviceFeatures::ESTIMATES));
        assert_eq!(pencil.device.axes.0 & (Axes::PRESSURE.0 | Axes::TILT.0 | Axes::TWIST.0), Axes::PRESSURE.0 | Axes::TILT.0 | Axes::TWIST.0);
        let down = send(&mut pencil, Down, &[touch(10., 1_000, Some(40), FORCE | ROLL)], &[touch(12., 9_000, None, 0)]);
        assert_eq!(shape(&down), [(Real, vec![(Down, Some((1, true)))]), (Predicted, vec![(Move, None)])]);
        assert!(down[0].flags().contains(SampleFlags::BARREL_TWIST) && down[0].flags().contains(SampleFlags::MEASURED_TILT));
        assert_eq!((down[0].first().position, down[0].first().tilt, down[0].first().time_ns), ([20., 40.], [FRAC_PI_4 as f32, 0.], 1_000));
        assert!(pencil.hover(&touch(0., 1_500, None, 0), 2., 99).is_none(), "an active Pencil contact suppresses hover");

        let history: Vec<_> = (0..10).map(|step| touch(11. + step as f64, 1_000 + step * 100, (step == 4).then_some(41), FORCE * u8::from(step == 4))).collect();
        let moved = send(&mut pencil, Move, &history, &[]);
        assert_eq!(moved.iter().map(|batch| (batch.kind(), batch.samples().len())).collect::<Vec<_>>(), [(Real, 8), (Real, 1)],
            "a redelivered sample is skipped and nine new ones split into runs of eight");
        assert_eq!(moved[0].samples()[3].estimate.map(|estimate| (estimate.token.get(), estimate.more_expected)), Some((2, true)));

        let partial = pencil.update(&PencilTouch { pressure: 0.75, location: [500., 500.], ..touch(0., 7_000, Some(40), ROLL) }, 120).unwrap();
        assert_eq!(shape(std::slice::from_ref(&partial)), [(Correction, vec![(Down, Some((1, true)))])]);
        assert_eq!((partial.first().pressure, partial.first().position, partial.first().time_ns), (0.75, [20., 40.], 1_000),
            "an update changes only the properties still expected and keeps the observation's time and phase");
        let last = pencil.update(&PencilTouch { roll: 1.5, ..touch(0., 7_100, Some(40), 0) }, 121).unwrap();
        assert_eq!((last.first().estimate.unwrap().more_expected, last.first().twist, last.first().pressure), (false, 1.5, 0.75));
        assert!(pencil.update(&touch(0., 7_200, Some(40), 0), 122).is_none(), "a resolved update index is retired");

        let lifted = send(&mut pencil, Up, &[touch(15., 1_400, Some(41), FORCE)], &[touch(16., 9_000, None, 0)]);
        assert_eq!(shape(&lifted), [(Correction, vec![(Move, Some((2, true)))]), (Real, vec![(Up, Some((2, true)))])],
            "a redelivered estimate corrects its sample and the lift keeps its token");
        assert_eq!(lifted[1].first().time_ns, 1_900, "the lift never precedes the newest sample");
        let late = pencil.update(&touch(15., 9_500, Some(41), 0), 130).unwrap();
        assert_eq!(shape(&[late]), [(Correction, vec![(Move, Some((2, false)))])], "updates after the lift still reach the stroke");

        let hover = pencil.hover(&PencilTouch { pressure: 0., distance: 0.4, ..touch(30., 20_000, None, 0) }, 2., 140).unwrap();
        assert_eq!((hover.first().phase, hover.first().distance, hover.first().position), (PenPhase::Hover, 0.4, [60., 40.]));
        send(&mut pencil, Down, &[touch(10., 30_000, Some(50), FORCE)], &[]);
        send(&mut pencil, PenPhase::Cancel, &[touch(10., 30_100, None, 0)], &[]);
        assert!(pencil.update(&touch(10., 30_200, Some(50), 0), 150).is_none(), "a cancelled contact drops its pending estimates");
        assert!(!pencil.drawing());
    }

    #[test]
    fn barrel_twist_follows_current_hover_and_clears_on_departure_or_contact_end() {
        let mut pencil = PencilInput::default();

        let pro_hover = pencil.hover(&PencilTouch { roll: 1.25, ..touch(10., 1_000, None, 0) }, 2., 10).unwrap();
        assert!(pro_hover.flags().contains(SampleFlags::BARREL_TWIST));
        assert!((pro_hover.first().twist - 1.25).abs() < 1e-6);

        let same_hover_zero = pencil.hover(&touch(11., 2_000, None, 0), 2., 11).unwrap();
        assert!(same_hover_zero.flags().contains(SampleFlags::BARREL_TWIST));

        pencil.leave_hover();
        let other_hover = pencil.hover(&touch(12., 3_000, None, 0), 2., 12).unwrap();
        assert!(!other_hover.flags().contains(SampleFlags::BARREL_TWIST));
        let other_down = send(&mut pencil, PenPhase::Down, &[touch(12., 4_000, None, 0)], &[]);
        assert!(!other_down[0].flags().contains(SampleFlags::BARREL_TWIST));
        send(&mut pencil, PenPhase::Up, &[touch(12., 5_000, None, 0)], &[]);

        let rolled_hover = pencil.hover(&PencilTouch { roll: 0.75, ..touch(13., 6_000, None, 0) }, 2., 13).unwrap();
        assert!(rolled_hover.flags().contains(SampleFlags::BARREL_TWIST));
        let zero_down_from_hover = send(&mut pencil, PenPhase::Down, &[touch(13., 7_000, None, 0)], &[]);
        assert!(zero_down_from_hover[0].flags().contains(SampleFlags::BARREL_TWIST));
        send(&mut pencil, PenPhase::Up, &[touch(13., 8_000, None, 0)], &[]);

        let next_zero_down = send(&mut pencil, PenPhase::Down, &[touch(14., 9_000, None, 0)], &[]);
        assert!(!next_zero_down[0].flags().contains(SampleFlags::BARREL_TWIST));
        let rolled_move = send(&mut pencil, PenPhase::Move, &[PencilTouch { roll: 1.5, ..touch(15., 10_000, None, 0) }], &[]);
        assert!(!rolled_move[0].flags().contains(SampleFlags::BARREL_TWIST));
        send(&mut pencil, PenPhase::Up, &[touch(16., 11_000, None, 0)], &[]);

        let coalesced_down = send(
            &mut pencil,
            PenPhase::Down,
            &[touch(17., 12_000, None, 0), PencilTouch { roll: 0.9, ..touch(18., 12_100, None, 0) }],
            &[],
        );
        assert!(coalesced_down[0].flags().contains(SampleFlags::BARREL_TWIST));
        send(&mut pencil, PenPhase::Cancel, &[touch(18., 12_200, None, 0)], &[]);

        let after_cancel_hover = pencil.hover(&touch(19., 13_000, None, 0), 2., 20).unwrap();
        assert!(!after_cancel_hover.flags().contains(SampleFlags::BARREL_TWIST));
    }

    #[test]
    fn uikit_roll_wraps_at_pi_and_tau_and_final_roll_correction_updates_twist() {
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        assert_eq!(uikit_roll(0.0), 0.0);
        assert_eq!(uikit_roll(-0.0), 0.0);
        assert!((uikit_roll(FRAC_PI_2) - 3.0 * FRAC_PI_2).abs() < 1e-12);
        assert!((uikit_roll(-FRAC_PI_2) - FRAC_PI_2).abs() < 1e-12);
        assert!((uikit_roll(PI) - PI).abs() < 1e-12);
        assert!((uikit_roll(-PI) - PI).abs() < 1e-12);
        assert!(uikit_roll(TAU).abs() < 1e-12);
        assert!(uikit_roll(-TAU).abs() < 1e-12);
        assert!((uikit_roll(0.5) - uikit_roll(1.0) - 0.5).abs() < 1e-12);

        let mut pencil = PencilInput::default();
        let down = send(&mut pencil, PenPhase::Down, &[touch(10., 1_000, Some(77), ROLL)], &[]);
        assert!(down[0].flags().contains(SampleFlags::BARREL_TWIST));
        assert_eq!(down[0].first().twist, 0.0);
        assert_eq!(down[0].first().estimate.map(|e| e.more_expected), Some(true));

        let final_roll = uikit_roll(FRAC_PI_2);
        let corrected = pencil
            .update(&PencilTouch { roll: final_roll, ..touch(10., 2_000, Some(77), 0) }, 105)
            .expect("final roll correction must be emitted when estimate bits clear");
        assert_eq!(corrected.kind(), content_input::BatchKind::Correction);
        assert!(corrected.flags().contains(SampleFlags::BARREL_TWIST));
        assert_eq!(corrected.first().estimate.map(|e| e.more_expected), Some(false));
        assert!((corrected.first().twist - final_roll as f32).abs() < 1e-6);
        send(&mut pencil, PenPhase::Up, &[touch(12., 3_000, None, 0)], &[]);
    }
}
